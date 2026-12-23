//! A small, read-only HDF5 reader: just enough of the format to read the SOFA files that
//! the SOFA toolboxes (netCDF-4) and h5py write. It reads a file that is already in memory
//! and treats every byte of it as untrusted: every address, length and count is checked
//! against the buffer and against the limits below, arithmetic is checked, recursion is
//! bounded by strictly decreasing tree levels or explicit depth limits, and nothing is
//! allocated from a size field before that size has been checked. Errors are plain
//! English; nothing here panics on bad input.
//!
//! Supported (docs/hrtf-library.md lists the same):
//! - superblock versions 0 to 3, 4- or 8-byte addresses and lengths, a user block before
//!   the superblock;
//! - object header versions 1 and 2 with continuation blocks;
//! - groups: the root group's links, stored as a symbol table (version 1 B-tree, local
//!   heap), as link messages, or densely (fractal heap with a name index B-tree of depth
//!   0 or 1); hard links only;
//! - attributes stored in the object header or densely (the same fractal heap / B-tree
//!   kinds); fixed-length strings, variable-length strings (global heap) and numbers;
//! - datasets: IEEE floats (4 or 8 bytes) and integers (1 to 8 bytes), either byte order;
//!   compact, contiguous or chunked storage; chunk indexes: version 1 B-tree (layout
//!   message version 3), single chunk, implicit and unpaged fixed array (version 4);
//!   filters deflate (1) and shuffle (2).
//!
//! Not supported, each refused with a message naming it: other filters (Fletcher-32,
//! szip, n-bit, scale-offset, plugins), extensible-array and version 2 B-tree chunk
//! indexes, paged fixed arrays, layout message versions 1 and 2, shared or committed
//! datatypes, soft and external links, huge or filtered fractal-heap objects, name index
//! B-trees deeper than one level, virtual datasets. Checksums are not verified (the
//! structure is checked instead).

use std::cell::Cell;

type R<T> = Result<T, String>;

/// Most bytes the whole file may expand to when its chunks are decompressed.
pub const MAX_DECOMPRESSED: u64 = 512 * 1024 * 1024;
/// Most bytes a single dataset may hold once read.
pub const MAX_DATASET_BYTES: u64 = 256 * 1024 * 1024;
/// Most header messages, links, attributes, tree nodes or chunks visited in one file.
const MAX_ITEMS: u64 = 2_000_000;
/// Most continuation blocks in one object header.
const MAX_CONTINUATIONS: usize = 256;
/// Deepest fractal heap indirect-block nesting followed.
const MAX_HEAP_DEPTH: u32 = 8;
/// Highest dataset rank accepted.
const MAX_RANK: usize = 8;
/// Longest attribute value decoded, in bytes.
const MAX_ATTR_BYTES: u64 = 1024 * 1024;

const SIGNATURE: &[u8; 8] = b"\x89HDF\r\n\x1a\n";

fn damaged(what: &str) -> String {
    format!(
        "The file is damaged or is not a complete HDF5/netCDF-4 file ({}).",
        what
    )
}

fn unsupported(what: &str) -> String {
    format!(
        "This SOFA file uses an HDF5 feature that Soundstage cannot read: {}.",
        what
    )
}

// ------------------------------------------------------------------ cursor

/// A bounds-checked little-endian reader over a slice.
#[derive(Clone)]
struct Cur<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn new(d: &'a [u8]) -> Self {
        Cur { d, p: 0 }
    }
    fn left(&self) -> usize {
        self.d.len().saturating_sub(self.p)
    }
    fn bytes(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self
            .p
            .checked_add(n)
            .ok_or_else(|| damaged("a length overflows"))?;
        let s = self
            .d
            .get(self.p..end)
            .ok_or_else(|| damaged("a structure runs past its end"))?;
        self.p = end;
        Ok(s)
    }
    fn skip(&mut self, n: usize) -> R<()> {
        self.bytes(n).map(|_| ())
    }
    fn u8(&mut self) -> R<u8> {
        Ok(self.bytes(1)?[0])
    }
    fn u16(&mut self) -> R<u16> {
        Ok(self.uv(2)? as u16)
    }
    fn u32(&mut self) -> R<u32> {
        Ok(self.uv(4)? as u32)
    }
    /// An unsigned little-endian integer of `n` (1 to 8) bytes.
    fn uv(&mut self, n: usize) -> R<u64> {
        if n == 0 || n > 8 {
            return Err(damaged("an integer field has an impossible size"));
        }
        let b = self.bytes(n)?;
        Ok(b.iter().rev().fold(0u64, |acc, &x| (acc << 8) | x as u64))
    }
    fn sig(&mut self, want: &[u8; 4], what: &str) -> R<()> {
        if self.bytes(4)? != want {
            return Err(damaged(&format!("{} signature missing", what)));
        }
        Ok(())
    }
}

/// Bytes needed for a field that holds values up to `max` (H5VM_limit_enc_size).
fn limit_enc_size(max: u64) -> usize {
    (63 - max.max(1).leading_zeros() as usize) / 8 + 1
}

fn log2_exact(v: u64) -> Option<u32> {
    if v != 0 && v.is_power_of_two() {
        Some(v.trailing_zeros())
    } else {
        None
    }
}

// ------------------------------------------------------------------ types

/// An element type, as far as the reader understands it.
#[derive(Clone, Debug, PartialEq)]
pub enum Dtype {
    Float {
        size: usize,
        big: bool,
    },
    Int {
        size: usize,
        big: bool,
        signed: bool,
    },
    FixedString {
        size: usize,
    },
    VarString,
    Other {
        class: u8,
        size: usize,
    },
}

impl Dtype {
    pub fn size(&self, offset_size: usize) -> usize {
        match *self {
            Dtype::Float { size, .. }
            | Dtype::Int { size, .. }
            | Dtype::FixedString { size }
            | Dtype::Other { size, .. } => size,
            Dtype::VarString => 4 + offset_size + 4,
        }
    }
    pub fn is_numeric(&self) -> bool {
        matches!(self, Dtype::Float { .. } | Dtype::Int { .. })
    }
    fn number(&self, b: &[u8]) -> f64 {
        match *self {
            Dtype::Float { size: 8, big } => {
                let a: [u8; 8] = b[..8].try_into().unwrap_or([0; 8]);
                if big {
                    f64::from_be_bytes(a)
                } else {
                    f64::from_le_bytes(a)
                }
            }
            Dtype::Float { size: 4, big } => {
                let a: [u8; 4] = b[..4].try_into().unwrap_or([0; 4]);
                (if big {
                    f32::from_be_bytes(a)
                } else {
                    f32::from_le_bytes(a)
                }) as f64
            }
            Dtype::Int { size, big, signed } => {
                let bytes = &b[..size];
                let mut v: u64 = 0;
                if big {
                    for &x in bytes {
                        v = (v << 8) | x as u64;
                    }
                } else {
                    for &x in bytes.iter().rev() {
                        v = (v << 8) | x as u64;
                    }
                }
                if signed && size < 8 && v & (1u64 << (size * 8 - 1)) != 0 {
                    v |= !0u64 << (size * 8);
                }
                if signed {
                    v as i64 as f64
                } else {
                    v as f64
                }
            }
            _ => f64::NAN,
        }
    }
}

/// Parses a datatype message. Returns the type and how many bytes it used.
fn parse_dtype(b: &[u8]) -> R<Dtype> {
    let mut c = Cur::new(b);
    let cv = c.u8()?;
    let (class, _version) = (cv & 0x0f, cv >> 4);
    let bits = [c.u8()?, c.u8()?, c.u8()?];
    let size = c.u32()? as usize;
    Ok(match class {
        0 => {
            if !(1..=8).contains(&size) {
                return Err(unsupported(&format!("{}-byte integers", size)));
            }
            let (offset, precision) = (c.u16()?, c.u16()?);
            if offset != 0 || precision as usize != size * 8 {
                return Err(unsupported("integers with padding bits"));
            }
            Dtype::Int {
                size,
                big: bits[0] & 1 != 0,
                signed: bits[0] & 8 != 0,
            }
        }
        1 => {
            if bits[0] & 0x40 != 0 {
                return Err(unsupported("VAX floating-point byte order"));
            }
            let big = bits[0] & 1 != 0;
            let (offset, precision) = (c.u16()?, c.u16()?);
            let (eloc, esize, mloc, msize) = (c.u8()?, c.u8()?, c.u8()?, c.u8()?);
            let bias = c.u32()?;
            let ieee = match size {
                8 => {
                    (offset, precision, eloc, esize, mloc, msize, bias)
                        == (0, 64, 52, 11, 0, 52, 1023)
                }
                4 => {
                    (offset, precision, eloc, esize, mloc, msize, bias)
                        == (0, 32, 23, 8, 0, 23, 127)
                }
                _ => false,
            };
            if !ieee {
                return Err(unsupported(&format!(
                    "a {}-byte floating-point format that is not IEEE 754",
                    size
                )));
            }
            Dtype::Float { size, big }
        }
        3 => Dtype::FixedString { size },
        9 => {
            // Variable-length: type 1 is a string; 0 a sequence.
            if bits[0] & 0x0f == 1 {
                Dtype::VarString
            } else {
                Dtype::Other { class, size }
            }
        }
        _ => Dtype::Other { class, size },
    })
}

/// A dataspace: `None` dims for a null space (no elements).
#[derive(Clone, Debug)]
pub struct Space {
    pub dims: Option<Vec<u64>>,
}

impl Space {
    pub fn count(&self) -> R<u64> {
        match &self.dims {
            None => Ok(0),
            Some(d) => d
                .iter()
                .try_fold(1u64, |a, &x| a.checked_mul(x))
                .ok_or_else(|| damaged("dataspace size overflows")),
        }
    }
}

fn parse_space(b: &[u8], sl: usize) -> R<Space> {
    let mut c = Cur::new(b);
    let version = c.u8()?;
    let rank = c.u8()? as usize;
    let flags = c.u8()?;
    let null = match version {
        1 => {
            c.skip(5)?;
            false
        }
        2 => {
            let t = c.u8()?;
            if t > 2 {
                return Err(damaged("unknown dataspace type"));
            }
            t == 2
        }
        _ => {
            return Err(unsupported(&format!(
                "dataspace message version {}",
                version
            )))
        }
    };
    if rank > 32 {
        return Err(damaged("dataspace rank above 32"));
    }
    let mut dims = Vec::with_capacity(rank);
    for _ in 0..rank {
        dims.push(c.uv(sl)?);
    }
    let _ = flags;
    Ok(Space {
        dims: if null { None } else { Some(dims) },
    })
}

// ------------------------------------------------------------------ messages

#[derive(Clone, Copy)]
struct Msg<'a> {
    kind: u16,
    flags: u8,
    data: &'a [u8],
}

/// A name and the raw attribute message it came from.
#[derive(Clone)]
pub struct RawAttr<'a> {
    pub name: String,
    msg: &'a [u8],
}

/// A decoded attribute value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    Numbers(Vec<f64>),
    /// A type this reader does not decode (compound, reference, ...).
    Other,
}

/// What a dataset is: its element type, shape, storage and filters.
#[derive(Clone, Debug)]
pub struct Dataset {
    pub dtype: Dtype,
    pub dims: Vec<u64>,
    layout: Layout,
    filters: Vec<(u16, Vec<u32>)>,
    header: u64,
}

#[derive(Clone, Debug)]
enum Layout {
    Compact { data: (u64, u64) },
    Contiguous { addr: Option<u64>, size: u64 },
    Chunked { chunk: Vec<u64>, index: ChunkIndex },
}

#[derive(Clone, Debug)]
enum ChunkIndex {
    BTreeV1(Option<u64>),
    Single {
        addr: Option<u64>,
        filtered: Option<(u64, u32)>,
    },
    Implicit(Option<u64>),
    FixedArray(Option<u64>),
}

/// One stored chunk: where it is, its stored size, its filter mask and its offsets.
struct Chunk {
    addr: u64,
    size: u64,
    mask: u32,
    offset: Vec<u64>,
}

// ------------------------------------------------------------------ file

/// An HDF5 file held in memory.
pub struct File<'a> {
    data: &'a [u8],
    base: u64,
    so: usize,
    sl: usize,
    root: u64,
    /// Bytes still allowed to be produced by decompression.
    budget: Cell<u64>,
    /// Structures still allowed to be visited.
    items: Cell<u64>,
}

impl<'a> File<'a> {
    /// Opens the file: finds and reads the superblock.
    pub fn open(data: &'a [u8]) -> R<File<'a>> {
        if data.starts_with(b"CDF\x01")
            || data.starts_with(b"CDF\x02")
            || data.starts_with(b"CDF\x05")
        {
            return Err("This is a netCDF classic file, not netCDF-4 (HDF5). SOFA files are netCDF-4; convert it with the SOFA toolbox first.".into());
        }
        let mut at = 0usize;
        let start = loop {
            if data.get(at..at + 8) == Some(&SIGNATURE[..]) {
                break at;
            }
            at = if at == 0 {
                512
            } else {
                at.checked_mul(2)
                    .ok_or_else(|| "Not an HDF5 file.".to_string())?
            };
            if at + 8 > data.len() {
                return Err("This is not a SOFA file: it has no HDF5 signature (SOFA files are netCDF-4/HDF5).".into());
            }
        };
        let mut c = Cur::new(&data[start..]);
        c.skip(8)?;
        let version = c.u8()?;
        let mut file = File {
            data,
            base: 0,
            so: 8,
            sl: 8,
            root: 0,
            budget: Cell::new(MAX_DECOMPRESSED),
            items: Cell::new(MAX_ITEMS),
        };
        match version {
            0 | 1 => {
                c.skip(4)?; // free-space, root symbol table, reserved, shared header versions
                file.so = c.u8()? as usize;
                file.sl = c.u8()? as usize;
                c.skip(1)?;
                c.skip(4)?; // group leaf and internal node K
                c.skip(4)?; // consistency flags
                if version == 1 {
                    c.skip(4)?;
                }
                file.check_sizes()?;
                let base = c.uv(file.so)?;
                c.skip(file.so * 3)?; // free space, end of file, driver info
                                      // Root group symbol table entry.
                c.skip(file.so)?;
                file.root = c.uv(file.so)?;
                file.base = base;
            }
            2 | 3 => {
                file.so = c.u8()? as usize;
                file.sl = c.u8()? as usize;
                c.skip(1)?;
                file.check_sizes()?;
                file.base = c.uv(file.so)?;
                c.skip(file.so * 2)?; // superblock extension, end of file
                file.root = c.uv(file.so)?;
            }
            v => return Err(unsupported(&format!("superblock version {}", v))),
        }
        if file.base > data.len() as u64 {
            return Err(damaged("the base address is outside the file"));
        }
        if file.is_undef(file.root) {
            return Err(damaged("there is no root group"));
        }
        Ok(file)
    }

    fn check_sizes(&self) -> R<()> {
        if ![2, 4, 8].contains(&self.so) || ![2, 4, 8].contains(&self.sl) {
            return Err(unsupported(&format!(
                "{}-byte addresses or {}-byte lengths",
                self.so, self.sl
            )));
        }
        Ok(())
    }

    fn is_undef(&self, a: u64) -> bool {
        a == if self.so == 8 {
            u64::MAX
        } else {
            (1u64 << (self.so * 8)) - 1
        }
    }

    fn addr(&self, c: &mut Cur) -> R<Option<u64>> {
        let a = c.uv(self.so)?;
        Ok(if self.is_undef(a) { None } else { Some(a) })
    }

    fn len(&self, c: &mut Cur) -> R<u64> {
        c.uv(self.sl)
    }

    /// Counts one visited structure against the file's limit.
    fn tick(&self, n: u64) -> R<()> {
        let left = self.items.get();
        if n > left {
            return Err(damaged("it has more structures than any SOFA file needs"));
        }
        self.items.set(left - n);
        Ok(())
    }

    /// The bytes from relative address `a` to the end of the file.
    fn at(&self, a: u64) -> R<&'a [u8]> {
        let abs = self
            .base
            .checked_add(a)
            .ok_or_else(|| damaged("an address overflows"))?;
        if abs >= self.data.len() as u64 {
            return Err(damaged("an address points past the end of the file"));
        }
        Ok(&self.data[abs as usize..])
    }

    /// `n` bytes at relative address `a`.
    fn slice(&self, a: u64, n: u64) -> R<&'a [u8]> {
        let s = self.at(a)?;
        if n > s.len() as u64 {
            return Err(damaged("a block runs past the end of the file"));
        }
        Ok(&s[..n as usize])
    }

    // -------------------------------------------------------- object headers

    /// Every message of the object header at `addr`, continuation blocks included.
    fn messages(&self, addr: u64) -> R<Vec<Msg<'a>>> {
        let start = self.at(addr)?;
        let mut out = Vec::new();
        let mut blocks: Vec<(u64, u64)> = Vec::new();
        let v2 = start.starts_with(b"OHDR");
        let mut corder = false;
        if v2 {
            let mut c = Cur::new(start);
            c.skip(4)?;
            if c.u8()? != 2 {
                return Err(unsupported("object header version other than 1 or 2"));
            }
            let flags = c.u8()?;
            if flags & 0x20 != 0 {
                c.skip(16)?;
            }
            if flags & 0x10 != 0 {
                c.skip(4)?;
            }
            corder = flags & 0x04 != 0;
            let size = c.uv(1 << (flags & 3))?;
            let msgs = self.slice(
                addr.checked_add(c.p as u64)
                    .ok_or_else(|| damaged("address overflow"))?,
                size,
            )?;
            self.parse_v2_block(msgs, corder, &mut out, &mut blocks)?;
        } else {
            let mut c = Cur::new(start);
            if c.u8()? != 1 {
                return Err(unsupported(
                    "object header version other than 1 or 2 (or a damaged header)",
                ));
            }
            c.skip(1)?;
            let _count = c.u16()?;
            c.skip(4)?; // reference count
            let size = c.u32()? as u64;
            let msgs = self.slice(
                addr.checked_add(16)
                    .ok_or_else(|| damaged("address overflow"))?,
                size,
            )?;
            self.parse_v1_block(msgs, &mut out, &mut blocks)?;
        }
        let mut done = 0;
        while let Some((a, n)) = blocks.pop() {
            done += 1;
            if done > MAX_CONTINUATIONS {
                return Err(damaged("an object header has too many continuation blocks"));
            }
            let b = self.slice(a, n)?;
            if v2 {
                if !b.starts_with(b"OCHK") || b.len() < 8 {
                    return Err(damaged("object header continuation signature missing"));
                }
                self.parse_v2_block(&b[4..b.len() - 4], corder, &mut out, &mut blocks)?;
            } else {
                self.parse_v1_block(b, &mut out, &mut blocks)?;
            }
        }
        Ok(out)
    }

    fn continuation(&self, m: &Msg<'a>, blocks: &mut Vec<(u64, u64)>) -> R<()> {
        let mut c = Cur::new(m.data);
        let a = self
            .addr(&mut c)?
            .ok_or_else(|| damaged("continuation block address missing"))?;
        let n = self.len(&mut c)?;
        blocks.push((a, n));
        Ok(())
    }

    fn parse_v1_block(
        &self,
        b: &'a [u8],
        out: &mut Vec<Msg<'a>>,
        blocks: &mut Vec<(u64, u64)>,
    ) -> R<()> {
        let mut c = Cur::new(b);
        while c.left() >= 8 {
            self.tick(1)?;
            let kind = c.u16()?;
            let size = c.u16()? as usize;
            let flags = c.u8()?;
            c.skip(3)?;
            let data = c.bytes(size)?;
            let m = Msg { kind, flags, data };
            if kind == 0x10 {
                self.continuation(&m, blocks)?;
            } else {
                out.push(m);
            }
        }
        Ok(())
    }

    fn parse_v2_block(
        &self,
        b: &'a [u8],
        corder: bool,
        out: &mut Vec<Msg<'a>>,
        blocks: &mut Vec<(u64, u64)>,
    ) -> R<()> {
        let mut c = Cur::new(b);
        let head = if corder { 6 } else { 4 };
        while c.left() >= head {
            self.tick(1)?;
            let kind = c.u8()? as u16;
            let size = c.u16()? as usize;
            let flags = c.u8()?;
            if corder {
                c.skip(2)?;
            }
            let data = c.bytes(size)?;
            let m = Msg { kind, flags, data };
            if kind == 0x10 {
                self.continuation(&m, blocks)?;
            } else {
                out.push(m);
            }
        }
        Ok(())
    }

    // -------------------------------------------------------------- groups

    /// The root group's hard links: (name, object header address).
    pub fn root_links(&self) -> R<Vec<(String, u64)>> {
        self.links(self.root)
    }

    fn links(&self, obj: u64) -> R<Vec<(String, u64)>> {
        let msgs = self.messages(obj)?;
        let mut out = Vec::new();
        for m in &msgs {
            match m.kind {
                0x11 => {
                    let mut c = Cur::new(m.data);
                    let tree = self.addr(&mut c)?;
                    let heap = self
                        .addr(&mut c)?
                        .ok_or_else(|| damaged("group heap missing"))?;
                    if let Some(tree) = tree {
                        let names = self.local_heap(heap)?;
                        self.group_btree(tree, names, None, &mut out)?;
                    }
                }
                0x06 => {
                    if let Some(l) = self.parse_link(m.data)? {
                        out.push(l);
                    }
                }
                0x02 => {
                    let mut c = Cur::new(m.data);
                    if c.u8()? != 0 {
                        return Err(unsupported("link info message version"));
                    }
                    let flags = c.u8()?;
                    if flags & 1 != 0 {
                        c.skip(8)?;
                    }
                    let heap = self.addr(&mut c)?;
                    let index = self.addr(&mut c)?;
                    if let (Some(heap), Some(index)) = (heap, index) {
                        let heap = FHeap::open(self, heap)?;
                        for rec in self.btree2_records(index, 5)? {
                            let id = rec
                                .get(4..)
                                .ok_or_else(|| damaged("link record too short"))?;
                            if let Some(l) = self.parse_link(heap.object(self, id)?)? {
                                out.push(l);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// A link message: Some((name, address)) for a hard link, None for others.
    fn parse_link(&self, b: &[u8]) -> R<Option<(String, u64)>> {
        self.tick(1)?;
        let mut c = Cur::new(b);
        if c.u8()? != 1 {
            return Err(unsupported("link message version"));
        }
        let flags = c.u8()?;
        let kind = if flags & 0x08 != 0 { c.u8()? } else { 0 };
        if flags & 0x04 != 0 {
            c.skip(8)?;
        }
        if flags & 0x10 != 0 {
            c.skip(1)?;
        }
        let n = c.uv(1 << (flags & 3))?;
        if n == 0 || n > 4096 {
            return Err(damaged("a link name has an impossible length"));
        }
        let name = String::from_utf8_lossy(c.bytes(n as usize)?).into_owned();
        if kind != 0 {
            return Ok(None);
        }
        let a = self
            .addr(&mut c)?
            .ok_or_else(|| damaged("a link has no address"))?;
        Ok(Some((name, a)))
    }

    /// The data segment of a local heap.
    fn local_heap(&self, addr: u64) -> R<&'a [u8]> {
        let mut c = Cur::new(self.at(addr)?);
        c.sig(b"HEAP", "local heap")?;
        c.skip(4)?;
        let size = self.len(&mut c)?;
        let _free = self.len(&mut c)?;
        let data = self
            .addr(&mut c)?
            .ok_or_else(|| damaged("local heap data missing"))?;
        self.slice(data, size)
    }

    /// Walks a version 1 B-tree of group nodes. `level` is the level the parent expects.
    fn group_btree(
        &self,
        addr: u64,
        names: &[u8],
        level: Option<u8>,
        out: &mut Vec<(String, u64)>,
    ) -> R<()> {
        self.tick(1)?;
        let mut c = Cur::new(self.at(addr)?);
        c.sig(b"TREE", "group B-tree")?;
        if c.u8()? != 0 {
            return Err(damaged("a group B-tree has the wrong node type"));
        }
        let lvl = c.u8()?;
        if level.is_some_and(|l| l != lvl) {
            return Err(damaged("a group B-tree's levels do not descend"));
        }
        let entries = c.u16()? as usize;
        c.skip(self.so * 2)?;
        let mut children = Vec::with_capacity(entries.min(1024));
        for _ in 0..entries {
            c.skip(self.sl)?; // key
            children.push(
                self.addr(&mut c)?
                    .ok_or_else(|| damaged("group B-tree child missing"))?,
            );
        }
        for child in children {
            if lvl > 0 {
                self.group_btree(child, names, Some(lvl - 1), out)?;
            } else {
                self.symbol_node(child, names, out)?;
            }
        }
        Ok(())
    }

    fn symbol_node(&self, addr: u64, names: &[u8], out: &mut Vec<(String, u64)>) -> R<()> {
        let mut c = Cur::new(self.at(addr)?);
        c.sig(b"SNOD", "symbol table node")?;
        c.skip(2)?;
        let n = c.u16()? as usize;
        self.tick(n as u64)?;
        for _ in 0..n {
            let name_off = c.uv(self.so)? as usize;
            let obj = self
                .addr(&mut c)?
                .ok_or_else(|| damaged("symbol table entry without object"))?;
            c.skip(4 + 4 + 16)?;
            let tail = names
                .get(name_off..)
                .ok_or_else(|| damaged("a link name lies outside its heap"))?;
            let end = tail
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| damaged("a link name is not terminated"))?;
            if end > 4096 {
                return Err(damaged("a link name is too long"));
            }
            out.push((String::from_utf8_lossy(&tail[..end]).into_owned(), obj));
        }
        Ok(())
    }

    // ---------------------------------------------------------- B-tree v2

    /// Every record of a version 2 B-tree of `kind` (5: link names, 8: attribute names).
    fn btree2_records(&self, addr: u64, kind: u8) -> R<Vec<&'a [u8]>> {
        let mut c = Cur::new(self.at(addr)?);
        c.sig(b"BTHD", "B-tree header")?;
        if c.u8()? != 0 {
            return Err(unsupported("version 2 B-tree header version"));
        }
        if c.u8()? != kind {
            return Err(damaged("a name index has the wrong record type"));
        }
        let node_size = c.u32()? as u64;
        let rec_size = c.u16()? as usize;
        let depth = c.u16()?;
        c.skip(2)?;
        let root = self.addr(&mut c)?;
        let root_n = c.u16()? as usize;
        let _total = self.len(&mut c)?;
        if rec_size == 0 || !(16..=1 << 20).contains(&node_size) {
            return Err(damaged("a B-tree has impossible node sizes"));
        }
        let mut out = Vec::new();
        let Some(root) = root else { return Ok(out) };
        match depth {
            0 => self.btree2_leaf(root, kind, rec_size, root_n, &mut out)?,
            1 => {
                let max_leaf = (node_size - 10) / rec_size as u64;
                let nsize = limit_enc_size(max_leaf);
                self.tick(1)?;
                let mut c = Cur::new(self.at(root)?);
                c.sig(b"BTIN", "B-tree internal node")?;
                c.skip(1)?;
                if c.u8()? != kind {
                    return Err(damaged("a B-tree node has the wrong record type"));
                }
                let mut recs = Vec::with_capacity(root_n.min(4096));
                for _ in 0..root_n {
                    recs.push(c.bytes(rec_size)?);
                }
                let mut kids = Vec::with_capacity(root_n + 1);
                for _ in 0..=root_n {
                    let a = self
                        .addr(&mut c)?
                        .ok_or_else(|| damaged("B-tree child missing"))?;
                    let n = c.uv(nsize)? as usize;
                    kids.push((a, n));
                }
                // Records of an internal node sit between its children's.
                for (i, (a, n)) in kids.into_iter().enumerate() {
                    self.btree2_leaf(a, kind, rec_size, n, &mut out)?;
                    if let Some(r) = recs.get(i) {
                        out.push(r);
                    }
                }
            }
            _ => {
                return Err(unsupported(
                    "a name index more than one level deep (too many names)",
                ))
            }
        }
        Ok(out)
    }

    fn btree2_leaf(
        &self,
        addr: u64,
        kind: u8,
        rec_size: usize,
        n: usize,
        out: &mut Vec<&'a [u8]>,
    ) -> R<()> {
        self.tick(1 + n as u64)?;
        let mut c = Cur::new(self.at(addr)?);
        c.sig(b"BTLF", "B-tree leaf")?;
        c.skip(1)?;
        if c.u8()? != kind {
            return Err(damaged("a B-tree leaf has the wrong record type"));
        }
        for _ in 0..n {
            out.push(c.bytes(rec_size)?);
        }
        Ok(())
    }

    // ---------------------------------------------------------- attributes

    /// The attributes of the object at `obj` (names and raw messages).
    pub fn attributes(&self, obj: u64) -> R<Vec<RawAttr<'a>>> {
        let msgs = self.messages(obj)?;
        self.attributes_of(&msgs)
    }

    /// The root group's attributes.
    pub fn root_attributes(&self) -> R<Vec<RawAttr<'a>>> {
        self.attributes(self.root)
    }

    fn attributes_of(&self, msgs: &[Msg<'a>]) -> R<Vec<RawAttr<'a>>> {
        let mut out = Vec::new();
        for m in msgs {
            match m.kind {
                0x0C => {
                    if m.flags & 0x02 != 0 {
                        continue; // a shared attribute message: not used by SOFA writers
                    }
                    self.tick(1)?;
                    out.push(RawAttr {
                        name: attr_name(m.data)?,
                        msg: m.data,
                    });
                }
                0x15 => {
                    let mut c = Cur::new(m.data);
                    if c.u8()? != 0 {
                        return Err(unsupported("attribute info message version"));
                    }
                    let flags = c.u8()?;
                    if flags & 1 != 0 {
                        c.skip(2)?;
                    }
                    let heap = self.addr(&mut c)?;
                    let index = self.addr(&mut c)?;
                    if let (Some(heap), Some(index)) = (heap, index) {
                        let heap = FHeap::open(self, heap)?;
                        for rec in self.btree2_records(index, 8)? {
                            let id = rec
                                .get(..heap.id_len)
                                .ok_or_else(|| damaged("attribute record too short"))?;
                            let flags = *rec
                                .get(heap.id_len)
                                .ok_or_else(|| damaged("attribute record too short"))?;
                            if flags & 0x02 != 0 {
                                continue; // shared
                            }
                            let msg = heap.object(self, id)?;
                            out.push(RawAttr {
                                name: attr_name(msg)?,
                                msg,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// Decodes an attribute's value.
    pub fn attr_value(&self, a: &RawAttr<'a>) -> R<Value> {
        let mut c = Cur::new(a.msg);
        let version = c.u8()?;
        let flags = c.u8()?;
        let name_size = c.u16()? as usize;
        let dt_size = c.u16()? as usize;
        let ds_size = c.u16()? as usize;
        if version == 3 {
            c.skip(1)?;
        }
        if flags & 0x03 != 0 {
            return Err(unsupported(&format!(
                "a shared datatype or dataspace in attribute \"{}\"",
                a.name
            )));
        }
        let pad = |n: usize| if version == 1 { n.div_ceil(8) * 8 } else { n };
        c.skip(pad(name_size))?;
        let dt = parse_dtype(c.bytes(dt_size)?)?;
        c.skip(pad(dt_size) - dt_size)?;
        let ds = parse_space(c.bytes(ds_size)?, self.sl)?;
        c.skip(pad(ds_size) - ds_size)?;
        let count = ds.count()?;
        let esize = dt.size(self.so) as u64;
        let total = count
            .checked_mul(esize)
            .ok_or_else(|| damaged("attribute size overflows"))?;
        if total > MAX_ATTR_BYTES {
            return Err(format!(
                "The attribute \"{}\" is larger than Soundstage reads ({} bytes).",
                a.name, total
            ));
        }
        let data = c.bytes(total as usize)?;
        Ok(match dt {
            Dtype::FixedString { size } => {
                let mut s = String::new();
                for i in 0..count as usize {
                    let part = &data[i * size..(i + 1) * size];
                    let end = part.iter().position(|&b| b == 0).unwrap_or(part.len());
                    s.push_str(&String::from_utf8_lossy(&part[..end]));
                }
                Value::Text(s)
            }
            Dtype::VarString => {
                let mut s = String::new();
                for i in 0..count as usize {
                    let mut e = Cur::new(&data[i * esize as usize..]);
                    let n = e.u32()? as u64;
                    let coll = self.addr(&mut e)?;
                    let idx = e.u32()?;
                    if n == 0 {
                        continue;
                    }
                    let coll = coll.ok_or_else(|| damaged("a string's heap is missing"))?;
                    let obj = self.global_object(coll, idx)?;
                    let part = obj
                        .get(..n as usize)
                        .ok_or_else(|| damaged("a string is longer than its heap object"))?;
                    let end = part.iter().position(|&b| b == 0).unwrap_or(part.len());
                    s.push_str(&String::from_utf8_lossy(&part[..end]));
                }
                Value::Text(s)
            }
            ref t if t.is_numeric() => Value::Numbers(
                (0..count as usize)
                    .map(|i| t.number(&data[i * esize as usize..]))
                    .collect(),
            ),
            _ => Value::Other,
        })
    }

    /// One object of a global heap collection.
    fn global_object(&self, coll: u64, index: u32) -> R<&'a [u8]> {
        let mut c = Cur::new(self.at(coll)?);
        c.sig(b"GCOL", "global heap")?;
        c.skip(4)?;
        let size = self.len(&mut c)?;
        let block = self.slice(coll, size)?;
        let mut c = Cur::new(block);
        c.skip(8 + self.sl)?;
        while c.left() >= 8 + self.sl {
            self.tick(1)?;
            let idx = c.u16()?;
            c.skip(6)?;
            let n = self.len(&mut c)?;
            if idx == 0 {
                break; // free space: the rest of the collection
            }
            if n > c.left() as u64 {
                return Err(damaged("a global heap object runs past its collection"));
            }
            let obj = c.bytes(n as usize)?;
            if idx as u32 == index {
                return Ok(obj);
            }
            c.skip(((n as usize).div_ceil(8) * 8 - n as usize).min(c.left()))?;
        }
        Err(damaged("a string's heap object is missing"))
    }

    // ---------------------------------------------------------- datasets

    /// Describes the dataset whose object header is at `addr`.
    pub fn dataset(&self, addr: u64, name: &str) -> R<Dataset> {
        let msgs = self.messages(addr)?;
        let mut dtype = None;
        let mut dims = None;
        let mut layout = None;
        let mut filters = Vec::new();
        for m in &msgs {
            let shared = m.flags & 0x02 != 0;
            match m.kind {
                0x01 => {
                    if shared {
                        return Err(unsupported(&format!("a shared dataspace in \"{}\"", name)));
                    }
                    dims = Some(parse_space(m.data, self.sl)?.dims.unwrap_or_default());
                }
                0x03 => {
                    if shared {
                        return Err(unsupported(&format!(
                            "a committed (shared) datatype in \"{}\"",
                            name
                        )));
                    }
                    dtype = Some(parse_dtype(m.data)?);
                }
                0x08 => layout = Some(self.parse_layout(m.data, name)?),
                0x0B => filters = parse_filters(m.data)?,
                _ => {}
            }
        }
        let dtype =
            dtype.ok_or_else(|| format!("\"{}\" is not a dataset (it has no datatype).", name))?;
        let dims = dims.ok_or_else(|| format!("\"{}\" has no dataspace.", name))?;
        let layout = layout.ok_or_else(|| format!("\"{}\" has no data layout.", name))?;
        if dims.len() > MAX_RANK {
            return Err(format!(
                "\"{}\" has {} dimensions; at most {} are read.",
                name,
                dims.len(),
                MAX_RANK
            ));
        }
        Ok(Dataset {
            dtype,
            dims,
            layout,
            filters,
            header: addr,
        })
    }

    fn parse_layout(&self, b: &[u8], name: &str) -> R<Layout> {
        let mut c = Cur::new(b);
        let version = c.u8()?;
        if !(3..=4).contains(&version) {
            return Err(unsupported(&format!(
                "data layout message version {} in \"{}\"",
                version, name
            )));
        }
        let class = c.u8()?;
        Ok(match class {
            0 => {
                let n = c.u16()? as u64;
                let at = (b.as_ptr() as usize - self.data.as_ptr() as usize + c.p) as u64;
                c.skip(n as usize)?;
                Layout::Compact { data: (at, n) }
            }
            1 => Layout::Contiguous {
                addr: self.addr(&mut c)?,
                size: self.len(&mut c)?,
            },
            2 if version == 3 => {
                let nd = c.u8()? as usize;
                if !(2..=MAX_RANK + 1).contains(&nd) {
                    return Err(unsupported(&format!(
                        "a {}-dimensional chunk in \"{}\"",
                        nd, name
                    )));
                }
                let tree = self.addr(&mut c)?;
                let mut chunk = Vec::with_capacity(nd);
                for _ in 0..nd {
                    chunk.push(c.u32()? as u64);
                }
                Layout::Chunked {
                    chunk,
                    index: ChunkIndex::BTreeV1(tree),
                }
            }
            2 => {
                let flags = c.u8()?;
                let nd = c.u8()? as usize;
                let enc = c.u8()? as usize;
                if !(1..=MAX_RANK + 1).contains(&nd) {
                    return Err(unsupported(&format!(
                        "a {}-dimensional chunk in \"{}\"",
                        nd, name
                    )));
                }
                let mut chunk = Vec::with_capacity(nd);
                for _ in 0..nd {
                    chunk.push(c.uv(enc)?);
                }
                let index = match c.u8()? {
                    1 => {
                        let filtered = if flags & 0x02 != 0 {
                            Some((self.len(&mut c)?, c.u32()?))
                        } else {
                            None
                        };
                        ChunkIndex::Single {
                            addr: self.addr(&mut c)?,
                            filtered,
                        }
                    }
                    2 => ChunkIndex::Implicit(self.addr(&mut c)?),
                    3 => {
                        c.skip(1)?;
                        ChunkIndex::FixedArray(self.addr(&mut c)?)
                    }
                    4 => {
                        return Err(unsupported(&format!(
                            "an extensible-array chunk index in \"{}\" (an unlimited dimension)",
                            name
                        )))
                    }
                    5 => {
                        return Err(unsupported(&format!(
                            "a version 2 B-tree chunk index in \"{}\"",
                            name
                        )))
                    }
                    t => return Err(damaged(&format!("unknown chunk index type {}", t))),
                };
                Layout::Chunked { chunk, index }
            }
            3 => return Err(unsupported(&format!("a virtual dataset (\"{}\")", name))),
            _ => return Err(damaged("unknown data layout class")),
        })
    }

    /// Reads a numeric dataset into f64 values, in row-major order.
    pub fn read_numbers(&self, ds: &Dataset, name: &str) -> R<Vec<f64>> {
        if !ds.dtype.is_numeric() {
            return Err(format!("\"{}\" does not hold numbers.", name));
        }
        let esize = ds.dtype.size(self.so) as u64;
        let count = ds
            .dims
            .iter()
            .try_fold(1u64, |a, &x| a.checked_mul(x))
            .ok_or_else(|| damaged("dataset size overflows"))?;
        let bytes = count
            .checked_mul(esize)
            .ok_or_else(|| damaged("dataset size overflows"))?;
        if bytes > MAX_DATASET_BYTES {
            return Err(format!(
                "\"{}\" holds {} MB, more than Soundstage reads ({} MB).",
                name,
                bytes / 1_000_000,
                MAX_DATASET_BYTES / 1_000_000
            ));
        }
        let mut out = vec![0f64; count as usize];
        let convert = |raw: &[u8], out: &mut [f64]| {
            for (i, v) in out.iter_mut().enumerate() {
                *v = ds.dtype.number(&raw[i * esize as usize..]);
            }
        };
        match &ds.layout {
            Layout::Compact { data: (at, n) } => {
                if *n < bytes {
                    return Err(damaged(&format!(
                        "\"{}\" holds less data than its shape needs",
                        name
                    )));
                }
                let raw = self
                    .data
                    .get(*at as usize..(*at + bytes) as usize)
                    .ok_or_else(|| damaged("compact data outside the file"))?;
                convert(raw, &mut out);
            }
            Layout::Contiguous { addr, size } => {
                if count == 0 {
                    return Ok(out);
                }
                let a =
                    addr.ok_or_else(|| format!("\"{}\" has no data stored in the file.", name))?;
                if *size < bytes {
                    return Err(damaged(&format!(
                        "\"{}\" holds less data than its shape needs",
                        name
                    )));
                }
                if !ds.filters.is_empty() {
                    return Err(unsupported("filters on contiguous data"));
                }
                convert(self.slice(a, bytes)?, &mut out);
            }
            Layout::Chunked { chunk, index } => {
                if count == 0 {
                    return Ok(out);
                }
                let rank = ds.dims.len();
                let cdims: Vec<u64> = if chunk.len() == rank + 1 {
                    if chunk[rank] != esize {
                        return Err(damaged(&format!(
                            "\"{}\"'s chunk element size does not match its type",
                            name
                        )));
                    }
                    chunk[..rank].to_vec()
                } else if chunk.len() == rank {
                    chunk.clone()
                } else {
                    return Err(damaged(&format!(
                        "\"{}\"'s chunk rank does not match its shape",
                        name
                    )));
                };
                if cdims.contains(&0) {
                    return Err(damaged("a chunk dimension is zero"));
                }
                let celems = cdims
                    .iter()
                    .try_fold(1u64, |a, &x| a.checked_mul(x))
                    .ok_or_else(|| damaged("chunk size overflows"))?;
                let cbytes = celems
                    .checked_mul(esize)
                    .ok_or_else(|| damaged("chunk size overflows"))?;
                if cbytes > MAX_DATASET_BYTES {
                    return Err(damaged("a chunk is larger than any SOFA file needs"));
                }
                let grid: Vec<u64> = ds
                    .dims
                    .iter()
                    .zip(&cdims)
                    .map(|(&d, &c)| d.div_ceil(c))
                    .collect();
                let ncells = grid
                    .iter()
                    .try_fold(1u64, |a, &x| a.checked_mul(x))
                    .ok_or_else(|| damaged("chunk count overflows"))?;
                self.tick(ncells)?;
                let chunks = self.chunks(ds, index, &cdims, &grid, cbytes, ncells)?;
                let mut seen = vec![false; ncells as usize];
                let mut buf = vec![0f64; celems as usize];
                for ch in chunks {
                    // The chunk's cell in the grid; offsets must be chunk-aligned.
                    let mut cell = 0u64;
                    for d in 0..rank {
                        let o = ch.offset[d];
                        if o % cdims[d] != 0 || o >= ds.dims[d] {
                            return Err(damaged(&format!(
                                "a chunk of \"{}\" is outside the dataset",
                                name
                            )));
                        }
                        cell = cell * grid[d] + o / cdims[d];
                    }
                    let raw = self.chunk_bytes(ds, &ch, cbytes)?;
                    convert(&raw, &mut buf);
                    seen[cell as usize] = true;
                    scatter(&buf, &cdims, &ch.offset, &ds.dims, &mut out);
                }
                if seen.iter().any(|s| !s) {
                    return Err(format!(
                        "Part of \"{}\" is missing from the file (chunks that were never written).",
                        name
                    ));
                }
            }
        }
        Ok(out)
    }

    /// The stored chunks of a chunked dataset.
    fn chunks(
        &self,
        ds: &Dataset,
        index: &ChunkIndex,
        cdims: &[u64],
        grid: &[u64],
        cbytes: u64,
        ncells: u64,
    ) -> R<Vec<Chunk>> {
        let rank = ds.dims.len();
        let grid_offset = |mut cell: u64| {
            let mut off = vec![0u64; rank];
            for d in (0..rank).rev() {
                off[d] = (cell % grid[d]) * cdims[d];
                cell /= grid[d];
            }
            off
        };
        let mut out = Vec::new();
        match *index {
            ChunkIndex::BTreeV1(None)
            | ChunkIndex::Implicit(None)
            | ChunkIndex::FixedArray(None)
            | ChunkIndex::Single { addr: None, .. } => {}
            ChunkIndex::BTreeV1(Some(a)) => self.chunk_btree(a, rank, None, ncells, &mut out)?,
            ChunkIndex::Single {
                addr: Some(a),
                filtered,
            } => {
                if ncells != 1 {
                    return Err(damaged("a single-chunk dataset has more than one chunk"));
                }
                let (size, mask) = filtered.unwrap_or((cbytes, 0));
                out.push(Chunk {
                    addr: a,
                    size,
                    mask,
                    offset: vec![0; rank],
                });
            }
            ChunkIndex::Implicit(Some(a)) => {
                if !ds.filters.is_empty() {
                    return Err(damaged("an implicit chunk index with filters"));
                }
                for cell in 0..ncells {
                    let at = cell
                        .checked_mul(cbytes)
                        .and_then(|o| o.checked_add(a))
                        .ok_or_else(|| damaged("chunk address overflows"))?;
                    out.push(Chunk {
                        addr: at,
                        size: cbytes,
                        mask: 0,
                        offset: grid_offset(cell),
                    });
                }
            }
            ChunkIndex::FixedArray(Some(a)) => {
                let mut c = Cur::new(self.at(a)?);
                c.sig(b"FAHD", "fixed array header")?;
                if c.u8()? != 0 {
                    return Err(unsupported("fixed array version"));
                }
                let client = c.u8()?;
                let entry = c.u8()? as usize;
                let page_bits = c.u8()?;
                let n = self.len(&mut c)?;
                let block = self.addr(&mut c)?;
                if n != ncells {
                    return Err(damaged("a fixed array does not match the chunk grid"));
                }
                if page_bits < 64 && n > (1u64 << page_bits) {
                    return Err(unsupported(
                        "a paged fixed-array chunk index (a very large dataset)",
                    ));
                }
                let Some(block) = block else { return Ok(out) };
                let mut c = Cur::new(self.at(block)?);
                c.sig(b"FADB", "fixed array data block")?;
                c.skip(2)?;
                c.skip(self.so)?;
                for cell in 0..n {
                    let at = self.addr(&mut c)?;
                    let (size, mask) = if client == 1 {
                        let w = entry
                            .checked_sub(self.so + 4)
                            .filter(|w| (1..=8).contains(w))
                            .ok_or_else(|| damaged("fixed array entry size"))?;
                        (c.uv(w)?, c.u32()?)
                    } else {
                        (cbytes, 0)
                    };
                    if let Some(at) = at {
                        out.push(Chunk {
                            addr: at,
                            size,
                            mask,
                            offset: grid_offset(cell),
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    /// Walks a version 1 B-tree of chunks.
    fn chunk_btree(
        &self,
        addr: u64,
        rank: usize,
        level: Option<u8>,
        ncells: u64,
        out: &mut Vec<Chunk>,
    ) -> R<()> {
        self.tick(1)?;
        let mut c = Cur::new(self.at(addr)?);
        c.sig(b"TREE", "chunk B-tree")?;
        if c.u8()? != 1 {
            return Err(damaged("a chunk B-tree has the wrong node type"));
        }
        let lvl = c.u8()?;
        if level.is_some_and(|l| l != lvl) {
            return Err(damaged("a chunk B-tree's levels do not descend"));
        }
        let entries = c.u16()? as usize;
        c.skip(self.so * 2)?;
        let mut kids = Vec::with_capacity(entries.min(4096));
        for _ in 0..entries {
            let size = c.u32()? as u64;
            let mask = c.u32()?;
            let mut offset = Vec::with_capacity(rank);
            for _ in 0..rank {
                offset.push(c.uv(8)?);
            }
            c.skip(8)?; // the element-size dimension's offset
            let child = self
                .addr(&mut c)?
                .ok_or_else(|| damaged("chunk B-tree child missing"))?;
            kids.push((size, mask, offset, child));
        }
        for (size, mask, offset, child) in kids {
            if lvl > 0 {
                self.chunk_btree(child, rank, Some(lvl - 1), ncells, out)?;
            } else {
                if out.len() as u64 >= ncells {
                    return Err(damaged("a dataset lists more chunks than it has"));
                }
                out.push(Chunk {
                    addr: child,
                    size,
                    mask,
                    offset,
                });
            }
        }
        Ok(())
    }

    /// A chunk's bytes after undoing its filters; exactly `cbytes` long.
    fn chunk_bytes(&self, ds: &Dataset, ch: &Chunk, cbytes: u64) -> R<Vec<u8>> {
        let mut data = self.slice(ch.addr, ch.size)?.to_vec();
        for (i, (id, cd)) in ds.filters.iter().enumerate().rev() {
            if i < 32 && ch.mask & (1 << i) != 0 {
                continue;
            }
            data = match *id {
                1 => {
                    let left = self.budget.get();
                    if cbytes > left {
                        return Err(format!("The file expands to more than {} MB when decompressed, more than any SOFA file needs.", MAX_DECOMPRESSED / 1_000_000));
                    }
                    self.budget.set(left - cbytes);
                    miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, cbytes as usize)
                        .map_err(|_| {
                            damaged(
                                "compressed data does not decompress to the size its chunk needs",
                            )
                        })?
                }
                2 => {
                    let size = cd
                        .first()
                        .map(|&s| s as usize)
                        .unwrap_or(ds.dtype.size(self.so));
                    unshuffle(&data, size)
                }
                3 => return Err(unsupported("the Fletcher-32 checksum filter")),
                4 => return Err(unsupported("the szip compression filter")),
                5 => return Err(unsupported("the n-bit filter")),
                6 => return Err(unsupported("the scale-offset filter")),
                other => {
                    return Err(unsupported(&format!(
                        "compression filter {} (only deflate and shuffle are read)",
                        other
                    )))
                }
            };
        }
        if data.len() as u64 != cbytes {
            return Err(damaged("a chunk does not have the size its shape needs"));
        }
        Ok(data)
    }

    /// The attributes of a dataset found by name in the root group.
    pub fn dataset_attributes(&self, ds: &Dataset) -> R<Vec<RawAttr<'a>>> {
        self.attributes(ds.header)
    }
}

/// The name of an attribute message.
fn attr_name(b: &[u8]) -> R<String> {
    let mut c = Cur::new(b);
    let version = c.u8()?;
    if !(1..=3).contains(&version) {
        return Err(unsupported(&format!(
            "attribute message version {}",
            version
        )));
    }
    c.skip(1)?;
    let n = c.u16()? as usize;
    c.skip(4)?;
    if version == 3 {
        c.skip(1)?;
    }
    if n == 0 || n > 4096 {
        return Err(damaged("an attribute name has an impossible length"));
    }
    let raw = c.bytes(n)?;
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    Ok(String::from_utf8_lossy(&raw[..end]).into_owned())
}

fn parse_filters(b: &[u8]) -> R<Vec<(u16, Vec<u32>)>> {
    let mut c = Cur::new(b);
    let version = c.u8()?;
    let n = c.u8()? as usize;
    if n > 32 {
        return Err(damaged("too many filters"));
    }
    if version == 1 {
        c.skip(6)?;
    } else if version != 2 {
        return Err(unsupported(&format!("filter pipeline version {}", version)));
    }
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let id = c.u16()?;
        let name_len = if version == 1 || id >= 256 {
            c.u16()? as usize
        } else {
            0
        };
        let _flags = c.u16()?;
        let ncd = c.u16()? as usize;
        if ncd > 64 {
            return Err(damaged("a filter has too many parameters"));
        }
        if version == 1 {
            c.skip(name_len.div_ceil(8) * 8)?;
        } else {
            c.skip(name_len)?;
        }
        let mut cd = Vec::with_capacity(ncd);
        for _ in 0..ncd {
            cd.push(c.u32()?);
        }
        if version == 1 && ncd % 2 == 1 {
            c.skip(4)?;
        }
        out.push((id, cd));
    }
    Ok(out)
}

/// Undoes the shuffle filter: byte j of element i was stored at j * count + i.
fn unshuffle(data: &[u8], size: usize) -> Vec<u8> {
    if size <= 1 {
        return data.to_vec();
    }
    let count = data.len() / size;
    let mut out = vec![0u8; data.len()];
    for j in 0..size {
        for i in 0..count {
            out[i * size + j] = data[j * count + i];
        }
    }
    let done = count * size;
    out[done..].copy_from_slice(&data[done..]);
    out
}

/// Copies a chunk's values into the dataset where they fall inside it.
fn scatter(buf: &[f64], cdims: &[u64], off: &[u64], dims: &[u64], out: &mut [f64]) {
    let rank = dims.len();
    if rank == 0 {
        if let (Some(o), Some(b)) = (out.first_mut(), buf.first()) {
            *o = *b;
        }
        return;
    }
    let last = rank - 1;
    let run = cdims[last].min(dims[last] - off[last]) as usize;
    let mut idx = vec![0u64; rank]; // chunk-local index of the run start (last stays 0)
    loop {
        // Inside the dataset in every dimension but the last?
        if (0..last).all(|d| off[d] + idx[d] < dims[d]) {
            let mut src = 0u64;
            let mut dst = 0u64;
            for d in 0..rank {
                src = src * cdims[d] + idx[d];
                dst = dst * dims[d] + off[d] + idx[d];
            }
            let (s, t) = (src as usize, dst as usize);
            out[t..t + run].copy_from_slice(&buf[s..s + run]);
        }
        // Next run.
        let mut d = last;
        loop {
            if d == 0 {
                return;
            }
            d -= 1;
            idx[d] += 1;
            if idx[d] < cdims[d] {
                break;
            }
            idx[d] = 0;
        }
    }
}

// ------------------------------------------------------------------ fractal heap

/// A fractal heap's header: enough to find managed objects.
struct FHeap {
    id_len: usize,
    checksummed: bool,
    max_heap_bits: u16,
    width: u64,
    start: u64,
    max_direct: u64,
    root: Option<u64>,
    rows: u64,
    off_size: usize,
    len_size: usize,
}

impl FHeap {
    fn open(f: &File, addr: u64) -> R<FHeap> {
        f.tick(1)?;
        let mut c = Cur::new(f.at(addr)?);
        c.sig(b"FRHP", "fractal heap")?;
        if c.u8()? != 0 {
            return Err(unsupported("fractal heap version"));
        }
        let id_len = c.u16()? as usize;
        let filters = c.u16()?;
        let flags = c.u8()?;
        let max_obj = c.u32()? as u64;
        f.len(&mut c)?; // next huge id
        f.addr(&mut c)?; // huge B-tree
        f.len(&mut c)?; // free space
        f.addr(&mut c)?; // free space manager
        for _ in 0..8 {
            f.len(&mut c)?;
        }
        let width = c.u16()? as u64;
        let start = f.len(&mut c)?;
        let max_direct = f.len(&mut c)?;
        let max_heap_bits = c.u16()?;
        c.skip(2)?;
        let root = f.addr(&mut c)?;
        let rows = c.u16()? as u64;
        if filters != 0 {
            return Err(unsupported(
                "compressed attribute or link storage (a filtered fractal heap)",
            ));
        }
        let (Some(_), Some(ld)) = (log2_exact(start), log2_exact(max_direct)) else {
            return Err(damaged(
                "a fractal heap has block sizes that are not powers of two",
            ));
        };
        if !(1..=4096).contains(&width)
            || start > max_direct
            || max_direct > 1 << 32
            || !(1..=64).contains(&max_heap_bits)
            || !(1..=64).contains(&id_len)
            || rows > 64
        {
            return Err(damaged("a fractal heap has impossible parameters"));
        }
        let off_size = (max_heap_bits as usize).div_ceil(8);
        let len_size = ((ld as usize).div_ceil(8)).min(limit_enc_size(max_obj));
        Ok(FHeap {
            id_len,
            checksummed: flags & 0x02 != 0,
            max_heap_bits,
            width,
            start,
            max_direct,
            root,
            rows,
            off_size,
            len_size,
        })
    }

    fn row_size(&self, r: u64) -> R<u64> {
        if r <= 1 {
            Ok(self.start)
        } else {
            1u64.checked_shl((r - 1) as u32)
                .and_then(|m| self.start.checked_mul(m))
                .ok_or_else(|| damaged("fractal heap row size overflows"))
        }
    }

    fn max_direct_rows(&self) -> u64 {
        (self.max_direct.trailing_zeros() - self.start.trailing_zeros()) as u64 + 2
    }

    /// The bytes of the managed (or tiny) object named by `id`.
    fn object<'a>(&self, f: &File<'a>, id: &'a [u8]) -> R<&'a [u8]> {
        f.tick(1)?;
        let id = id
            .get(..self.id_len)
            .ok_or_else(|| damaged("heap id too short"))?;
        let first = id[0];
        if first >> 6 != 0 {
            return Err(unsupported("heap id version"));
        }
        match (first >> 4) & 3 {
            0 => {}
            2 => {
                let n = (first & 0x0f) as usize + 1;
                return id
                    .get(1..1 + n)
                    .ok_or_else(|| damaged("tiny heap object too long"));
            }
            1 => return Err(unsupported("huge fractal-heap objects")),
            _ => return Err(damaged("unknown heap id type")),
        }
        let mut c = Cur::new(&id[1..]);
        let off = c.uv(self.off_size)?;
        let len = c.uv(self.len_size)?;
        let root = self
            .root
            .ok_or_else(|| damaged("an empty heap is referenced"))?;
        let (block, block_off, span) = if self.rows == 0 {
            (root, 0, self.start)
        } else {
            self.find(f, root, self.rows, 0, off, 0)?
        };
        // Check the direct block's header, then take the object.
        let mut h = Cur::new(f.at(block)?);
        h.sig(b"FHDB", "fractal heap direct block")?;
        h.skip(1 + f.so)?;
        let stated = h.uv(self.off_size)?;
        if stated != block_off {
            return Err(damaged("a fractal heap block is not where its index says"));
        }
        let header = (5 + f.so + self.off_size + if self.checksummed { 4 } else { 0 }) as u64;
        let inside = off - block_off;
        if inside < header || inside.checked_add(len).map_or(true, |e| e > span) {
            return Err(damaged("a heap object lies outside its block"));
        }
        f.slice(
            block
                .checked_add(inside)
                .ok_or_else(|| damaged("address overflow"))?,
            len,
        )
    }

    /// Finds the direct block that holds heap offset `target` under the indirect block at
    /// `addr` (which starts at heap offset `base` and has `rows` rows).
    fn find(
        &self,
        f: &File,
        addr: u64,
        rows: u64,
        base: u64,
        target: u64,
        depth: u32,
    ) -> R<(u64, u64, u64)> {
        if depth > MAX_HEAP_DEPTH || rows > 64 {
            return Err(damaged("fractal heap nesting is too deep"));
        }
        f.tick(1)?;
        let mut c = Cur::new(f.at(addr)?);
        c.sig(b"FHIB", "fractal heap indirect block")?;
        c.skip(1 + f.so + self.off_size)?;
        let dmax = self.max_direct_rows();
        let mut cursor = base;
        for r in 0..rows {
            let span = self.row_size(r)?;
            for _ in 0..self.width {
                let child = f.addr(&mut c)?;
                let end = cursor
                    .checked_add(span)
                    .ok_or_else(|| damaged("heap offsets overflow"))?;
                if (cursor..end).contains(&target) {
                    let child =
                        child.ok_or_else(|| damaged("a heap object's block was never written"))?;
                    if r < dmax {
                        return Ok((child, cursor, span));
                    }
                    let lw = (self.start.checked_mul(self.width))
                        .and_then(log2_exact)
                        .ok_or_else(|| damaged("fractal heap width is not a power of two"))?;
                    let ls = log2_exact(span).ok_or_else(|| damaged("fractal heap row size"))?;
                    let nrows = (ls as u64)
                        .checked_sub(lw as u64)
                        .ok_or_else(|| damaged("fractal heap rows"))?
                        + 1;
                    return self.find(f, child, nrows, cursor, target, depth + 1);
                }
                cursor = end;
            }
        }
        let _ = self.max_heap_bits;
        Err(damaged("a heap object's offset is outside its heap"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unshuffle_restores_elements() {
        // Two 4-byte elements shuffled: bytes 0 of both, then bytes 1 of both, ...
        let shuffled = [1, 5, 2, 6, 3, 7, 4, 8, 9];
        assert_eq!(unshuffle(&shuffled, 4), vec![1, 2, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn scatter_clips_edge_chunks() {
        // A 3x5 dataset, chunk 2x3 at offset (2, 3): only (2,3) and (2,4) are inside.
        let mut out = vec![0.0; 15];
        let buf = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        scatter(&buf, &[2, 3], &[2, 3], &[3, 5], &mut out);
        assert_eq!(out[13], 1.0);
        assert_eq!(out[14], 2.0);
        assert_eq!(out.iter().filter(|&&v| v != 0.0).count(), 2);
    }

    #[test]
    fn enc_sizes_match_the_library() {
        assert_eq!(limit_enc_size(255), 1);
        assert_eq!(limit_enc_size(256), 2);
        assert_eq!(limit_enc_size(65535), 2);
        assert_eq!(limit_enc_size(65536), 3);
    }

    #[test]
    fn non_hdf5_bytes_are_refused() {
        assert!(File::open(b"").is_err());
        assert!(File::open(b"CDF\x01rest")
            .err()
            .unwrap()
            .contains("netCDF classic"));
        assert!(File::open(&[0u8; 4096])
            .err()
            .unwrap()
            .contains("no HDF5 signature"));
    }
}
