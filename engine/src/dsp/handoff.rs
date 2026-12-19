//! A lock-free mailbox for handing prepared objects from the control thread to the
//! audio thread without the audio thread ever allocating or freeing memory.
//!
//! The control thread `send`s a boxed value; the audio thread `take`s it, uses it, and
//! `retire`s whatever it replaces. Retired values are freed by the control thread on its
//! next `send` or `collect`. The audio thread only takes a new value while the retired
//! slot is empty, so retiring after a take always succeeds and never has to free.
//!
//! One producer (the command thread) and one consumer (the renderer) at a time.

use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};

pub struct Mailbox<T: Send> {
    pending: AtomicPtr<T>,
    retired: AtomicPtr<T>,
}

impl<T: Send> Default for Mailbox<T> {
    fn default() -> Self {
        Mailbox { pending: AtomicPtr::new(ptr::null_mut()), retired: AtomicPtr::new(ptr::null_mut()) }
    }
}

impl<T: Send> Mailbox<T> {
    /// Control side: frees anything retired, then posts `value`. An earlier post that the
    /// consumer has not taken yet is replaced and freed here.
    pub fn send(&self, value: Box<T>) {
        self.collect();
        let old = self.pending.swap(Box::into_raw(value), Ordering::AcqRel);
        if !old.is_null() {
            // SAFETY: a non-null pointer in `pending` came from Box::into_raw in `send`
            // and, having been swapped out, is owned by us alone.
            drop(unsafe { Box::from_raw(old) });
        }
    }

    /// Control side: frees whatever the consumer retired.
    pub fn collect(&self) {
        let old = self.retired.swap(ptr::null_mut(), Ordering::AcqRel);
        if !old.is_null() {
            // SAFETY: only `retire` stores non-null pointers here, each from a Box the
            // consumer owned; swapping it out makes it ours.
            drop(unsafe { Box::from_raw(old) });
        }
    }

    /// Control side: drops an untaken post (used when the consumer starts fresh).
    pub fn clear_pending(&self) {
        let old = self.pending.swap(ptr::null_mut(), Ordering::AcqRel);
        if !old.is_null() {
            // SAFETY: as in `send`.
            drop(unsafe { Box::from_raw(old) });
        }
    }

    /// Consumer side (real-time safe): the newest post, if there is one and the retired
    /// slot is free.
    pub fn take(&self) -> Option<Box<T>> {
        if !self.retired.load(Ordering::Acquire).is_null() {
            return None;
        }
        let p = self.pending.swap(ptr::null_mut(), Ordering::AcqRel);
        if p.is_null() {
            None
        } else {
            // SAFETY: as in `send`; the swap transferred ownership to us.
            Some(unsafe { Box::from_raw(p) })
        }
    }

    /// Consumer side (real-time safe): hands a value back for the control side to free.
    /// Fails, returning the value, only if something retired earlier was not collected
    /// yet; that cannot happen when each retire follows a successful `take`.
    pub fn retire(&self, value: Box<T>) -> Result<(), Box<T>> {
        let raw = Box::into_raw(value);
        match self.retired.compare_exchange(ptr::null_mut(), raw, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => Ok(()),
            // SAFETY: the exchange failed, so `raw` was not published and is still ours.
            Err(_) => Err(unsafe { Box::from_raw(raw) }),
        }
    }

    /// Whether a post is waiting.
    pub fn has_pending(&self) -> bool {
        !self.pending.load(Ordering::Acquire).is_null()
    }
}

impl<T: Send> Drop for Mailbox<T> {
    fn drop(&mut self) {
        self.clear_pending();
        self.collect();
    }
}

// SAFETY: the mailbox only moves `T` values between threads through atomic swaps; each
// value has exactly one owner at a time.
unsafe impl<T: Send> Sync for Mailbox<T> {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    struct Counted(Arc<AtomicUsize>, u32);
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn values_are_freed_on_the_control_side() {
        let freed = Arc::new(AtomicUsize::new(0));
        let m: Mailbox<Counted> = Mailbox::default();
        m.send(Box::new(Counted(freed.clone(), 1)));
        m.send(Box::new(Counted(freed.clone(), 2))); // replaces the untaken first one
        assert_eq!(freed.load(Ordering::SeqCst), 1);
        let got = m.take().expect("a post");
        assert_eq!(got.1, 2);
        assert!(m.take().is_none());
        m.retire(got).ok().expect("retire after take succeeds");
        assert_eq!(freed.load(Ordering::SeqCst), 1); // not freed by the consumer
        m.send(Box::new(Counted(freed.clone(), 3)));
        assert_eq!(freed.load(Ordering::SeqCst), 2); // the retired one, freed by send
        // While something retired is uncollected, take waits.
        let v = m.take().unwrap();
        m.retire(v).ok().unwrap();
        m.send(Box::new(Counted(freed.clone(), 4)));
        let v = m.take().unwrap();
        assert!(m.retire(Box::new(Counted(freed.clone(), 5))).is_ok());
        assert!(m.take().is_none());
        let back = m.retire(v).err().expect("slot is full");
        assert_eq!(back.1, 4);
        drop(back);
        drop(m);
        assert_eq!(freed.load(Ordering::SeqCst), 5); // every value, exactly once
    }

    #[test]
    fn threads_hand_over_every_value_exactly_once() {
        let freed = Arc::new(AtomicUsize::new(0));
        let m = Arc::new(Mailbox::<Counted>::default());
        let consumer = {
            let m = m.clone();
            std::thread::spawn(move || {
                let mut last = 0;
                let mut seen = 0;
                while last < 2000 {
                    if let Some(v) = m.take() {
                        assert!(v.1 > last, "values arrive in order");
                        last = v.1;
                        seen += 1;
                        m.retire(v).ok().expect("retire");
                    }
                    std::hint::spin_loop();
                }
                seen
            })
        };
        for i in 1..=2000 {
            m.send(Box::new(Counted(freed.clone(), i)));
        }
        // The control side keeps collecting, as the command thread does on its timers.
        while !consumer.is_finished() {
            m.collect();
            std::thread::yield_now();
        }
        let seen = consumer.join().unwrap();
        drop(m);
        assert!(seen >= 1);
        assert_eq!(freed.load(Ordering::SeqCst), 2000);
    }
}
