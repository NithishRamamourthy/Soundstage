//! Importing an AES69 SOFA file (convention SimpleFreeFieldHRIR) as an ear profile: read
//! the file with the bounded HDF5 reader in `hdf5`, check that it holds what an ear
//! profile needs, and convert it to an SSHR pack with the same processing as
//! tools/ear-profiles/build.py (`convert`). Control-thread code; the file is untrusted
//! input, so every check below ends in a plain-English refusal rather than a panic, and
//! the whole read and conversion also runs under `catch_unwind` as a last line of defence.
//! docs/hrtf-library.md lists what is supported.

pub mod convert;
pub mod hdf5;

use hdf5::{File, RawAttr, Value};

/// Largest SOFA file read.
pub const MAX_SOFA_BYTES: u64 = 100 * 1024 * 1024;
/// Most measurements (directions) accepted.
pub const MAX_MEASUREMENTS: u64 = 100_000;
/// Fewest and most samples per impulse response accepted.
pub const MIN_TAPS: u64 = 16;
pub const MAX_TAPS: u64 = 16_384;
/// Longest metadata text kept from the file.
const MAX_TEXT: usize = 2000;

/// Text attributes of the file that describe it (empty when absent).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SofaMeta {
    pub conventions: String,
    pub conventions_version: String,
    pub title: String,
    pub license: String,
    pub organization: String,
    pub references: String,
    pub database: String,
    pub listener: String,
    pub comment: String,
    pub date_created: String,
    pub application: String,
}

/// What an import needs from a SOFA file.
#[derive(Clone, Debug)]
pub struct Sofa {
    /// Measurements x 2 ears x taps, row-major.
    pub ir: Vec<f64>,
    pub measurements: usize,
    pub taps: usize,
    /// Azimuth (degrees, anticlockwise, 90 = left), elevation (degrees), distance (m).
    pub positions: Vec<[f64; 3]>,
    pub rate: f64,
    /// "spherical" or "cartesian", as stored.
    pub position_type: String,
    pub meta: SofaMeta,
}

/// A converted file: the pack plus what was read.
#[derive(Clone, Debug)]
pub struct Imported {
    pub pack: Vec<u8>,
    pub directions: usize,
    pub facts: convert::Facts,
    pub meta: SofaMeta,
    pub taps: usize,
    pub position_type: String,
}

/// Reads and converts a SOFA file held in memory.
pub fn import_bytes(bytes: &[u8]) -> Result<Imported, String> {
    if bytes.len() as u64 > MAX_SOFA_BYTES {
        return Err(format!(
            "The file is too large for a SOFA ear profile ({} MB; the limit is {} MB).",
            bytes.len() / 1_000_000,
            MAX_SOFA_BYTES / 1_000_000
        ));
    }
    let run = || -> Result<Imported, String> {
        let sofa = read(bytes)?;
        let p = convert::convert(
            &sofa.ir,
            sofa.measurements,
            sofa.taps,
            &sofa.positions,
            sofa.rate,
        )?;
        Ok(Imported {
            pack: p.bytes,
            directions: p.directions,
            facts: p.facts,
            meta: sofa.meta,
            taps: sofa.taps,
            position_type: sofa.position_type,
        })
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(r) => r,
        Err(_) => Err(
            "The SOFA file could not be read (the reader stopped on an unexpected structure)."
                .into(),
        ),
    }
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_TEXT)
        .collect()
}

/// Finds an attribute by name (exact, then ignoring case).
fn find<'b, 'a>(attrs: &'b [RawAttr<'a>], name: &str) -> Option<&'b RawAttr<'a>> {
    attrs
        .iter()
        .find(|a| a.name == name)
        .or_else(|| attrs.iter().find(|a| a.name.eq_ignore_ascii_case(name)))
}

/// A text attribute; `None` when absent, empty, or not text.
fn text(f: &File, attrs: &[RawAttr], name: &str) -> Option<String> {
    let a = find(attrs, name)?;
    match f.attr_value(a) {
        Ok(Value::Text(s)) => Some(clean(&s)).filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// Reads the parts of a SOFA file an ear profile needs, checking each.
pub fn read(bytes: &[u8]) -> Result<Sofa, String> {
    let f = File::open(bytes)?;
    let globals = f.root_attributes()?;
    let conventions = text(&f, &globals, "Conventions").unwrap_or_default();
    if !conventions.eq_ignore_ascii_case("SOFA") {
        return Err(if conventions.is_empty() {
            "This HDF5 file is not a SOFA file (it has no Conventions = \"SOFA\" attribute).".into()
        } else {
            format!(
                "This file is not a SOFA file (its Conventions attribute is \"{}\").",
                conventions
            )
        });
    }
    let sofa_conv = text(&f, &globals, "SOFAConventions").unwrap_or_default();
    if !sofa_conv.eq_ignore_ascii_case("SimpleFreeFieldHRIR") {
        let why = match sofa_conv.to_ascii_lowercase().as_str() {
            "" => "it does not name its SOFA convention".to_string(),
            "simplefreefieldhrtf" | "simplefreefieldsos" => format!("it uses the {} convention, which stores filters rather than impulse responses", sofa_conv),
            c if c.contains("brir") || c.contains("drir") || c.contains("room") => format!("it uses the {} convention, which holds room responses, not free-field ear responses", sofa_conv),
            _ => format!("it uses the {} convention", sofa_conv),
        };
        return Err(format!("This SOFA file cannot be imported: {}. Soundstage imports SimpleFreeFieldHRIR files (head-related impulse responses measured in free field).", why));
    }
    if let Some(dt) = text(&f, &globals, "DataType") {
        if !dt.eq_ignore_ascii_case("FIR") {
            return Err(format!("This SOFA file stores its data as \"{}\"; Soundstage imports impulse responses (DataType FIR).", dt));
        }
    }
    let meta = SofaMeta {
        conventions: sofa_conv,
        conventions_version: text(&f, &globals, "SOFAConventionsVersion").unwrap_or_default(),
        title: text(&f, &globals, "Title").unwrap_or_default(),
        license: text(&f, &globals, "License").unwrap_or_default(),
        organization: text(&f, &globals, "Organization").unwrap_or_default(),
        references: text(&f, &globals, "References").unwrap_or_default(),
        database: text(&f, &globals, "DatabaseName").unwrap_or_default(),
        listener: text(&f, &globals, "ListenerShortName").unwrap_or_default(),
        comment: text(&f, &globals, "Comment").unwrap_or_default(),
        date_created: text(&f, &globals, "DateCreated").unwrap_or_default(),
        application: text(&f, &globals, "ApplicationName").unwrap_or_default(),
    };

    let links = f.root_links()?;
    let link = |name: &str| links.iter().find(|(n, _)| n == name).map(|(_, a)| *a);

    // Data.IR: measurements x receivers x samples.
    let ir_addr =
        link("Data.IR").ok_or("This SOFA file has no Data.IR variable (the impulse responses).")?;
    let ir_ds = f.dataset(ir_addr, "Data.IR")?;
    if ir_ds.dims.len() != 3 {
        return Err(format!("Data.IR has {} dimensions; SimpleFreeFieldHRIR stores 3 (measurements, receivers, samples).", ir_ds.dims.len()));
    }
    let (m, r, n) = (ir_ds.dims[0], ir_ds.dims[1], ir_ds.dims[2]);
    if r != 2 {
        return Err(format!(
            "Data.IR has {} receivers; an ear profile needs exactly 2 (the left and right ear).",
            r
        ));
    }
    if !(3..=MAX_MEASUREMENTS).contains(&m) {
        return Err(format!(
            "Data.IR has {} measurements; Soundstage imports 3 to {}.",
            m, MAX_MEASUREMENTS
        ));
    }
    if !(MIN_TAPS..=MAX_TAPS).contains(&n) {
        return Err(format!(
            "Each impulse response has {} samples; Soundstage imports {} to {}.",
            n, MIN_TAPS, MAX_TAPS
        ));
    }
    if !ir_ds.dtype.is_numeric() {
        return Err("Data.IR does not hold numbers.".into());
    }

    // Data.SamplingRate: one value, or one per measurement (all equal), in hertz.
    let fs_addr =
        link("Data.SamplingRate").ok_or("This SOFA file has no Data.SamplingRate variable.")?;
    let fs_ds = f.dataset(fs_addr, "Data.SamplingRate")?;
    if let Some(u) = text(&f, &f.dataset_attributes(&fs_ds)?, "Units") {
        if !u.eq_ignore_ascii_case("hertz") && !u.eq_ignore_ascii_case("hz") {
            return Err(format!(
                "Data.SamplingRate is in \"{}\"; SOFA uses hertz.",
                u
            ));
        }
    }
    let rates = f.read_numbers(&fs_ds, "Data.SamplingRate")?;
    if rates.is_empty() || !(rates.len() == 1 || rates.len() as u64 == m) {
        return Err("Data.SamplingRate must hold one value (or one per measurement).".into());
    }
    let rate = rates[0];
    if !rate.is_finite() || rates.iter().any(|&x| x != rate) {
        return Err("Data.SamplingRate holds differing or invalid values; Soundstage needs one sample rate for every measurement.".into());
    }
    if !(8000.0..=384_000.0).contains(&rate) {
        return Err(format!(
            "The sample rate {} Hz is outside 8 to 384 kHz.",
            rate
        ));
    }
    if (rate - rate.round()).abs() > 1e-6 * rate {
        return Err(format!(
            "The sample rate {} Hz is not a whole number of hertz.",
            rate
        ));
    }
    convert::resample_factors(rate.round_ties_even() as u64)?;

    // SourcePosition: measurements x 3, spherical degrees or cartesian metres.
    let sp_addr = link("SourcePosition")
        .ok_or("This SOFA file has no SourcePosition variable (the measured directions).")?;
    let sp_ds = f.dataset(sp_addr, "SourcePosition")?;
    if sp_ds.dims.len() != 2 || sp_ds.dims[1] != 3 {
        return Err(format!(
            "SourcePosition has the shape {:?}; it must be {} x 3 (one direction per measurement).",
            sp_ds.dims, m
        ));
    }
    if sp_ds.dims[0] != m {
        return Err(format!(
            "SourcePosition lists {} directions but Data.IR holds {} measurements.",
            sp_ds.dims[0], m
        ));
    }
    let sp_attrs = f.dataset_attributes(&sp_ds)?;
    let kind = text(&f, &sp_attrs, "Type")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let units = text(&f, &sp_attrs, "Units")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let tokens: Vec<&str> = units
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .collect();
    let is_metre = |t: &str| matches!(t, "metre" | "meter" | "metres" | "meters" | "m");
    let is_degree = |t: &str| t.starts_with("deg");
    let spherical_units =
        tokens.len() == 3 && is_degree(tokens[0]) && is_degree(tokens[1]) && is_metre(tokens[2]);
    let cartesian_units =
        (tokens.len() == 1 || tokens.len() == 3) && tokens.iter().all(|t| is_metre(t));
    let cartesian = match kind.as_str() {
        "spherical" => {
            if !spherical_units && !units.is_empty() {
                return Err(format!("SourcePosition is spherical but its units are \"{}\"; Soundstage reads degree, degree, metre.", units));
            }
            false
        }
        "cartesian" => {
            if !cartesian_units && !units.is_empty() {
                return Err(format!("SourcePosition is cartesian but its units are \"{}\"; Soundstage reads metres.", units));
            }
            true
        }
        "" if spherical_units => false,
        "" if cartesian_units => true,
        "" => return Err("SourcePosition does not say whether it is spherical or cartesian (no Type or Units).".into()),
        other => return Err(format!("SourcePosition uses the \"{}\" coordinate type; Soundstage reads spherical or cartesian.", other)),
    };
    let raw_pos = f.read_numbers(&sp_ds, "SourcePosition")?;
    if raw_pos.iter().any(|v| !v.is_finite()) {
        return Err("SourcePosition holds values that are not numbers (NaN or infinity).".into());
    }
    let mut positions = Vec::with_capacity(m as usize);
    for p in raw_pos.chunks_exact(3) {
        let (a, b, c) = (p[0], p[1], p[2]);
        positions.push(if cartesian {
            // As build.py: azimuth atan2(y, x), elevation asin(z / r).
            let r = (a * a + b * b + c * c).sqrt();
            [
                b.atan2(a).to_degrees(),
                (c / r.max(1e-9)).asin().to_degrees(),
                r,
            ]
        } else {
            [a, b, c]
        });
    }
    if positions.iter().any(|p| !(-90.5..=90.5).contains(&p[1])) {
        return Err("SourcePosition has elevations outside -90 to 90 degrees.".into());
    }

    // Data.Delay: the pipeline expects the time of arrival inside each response.
    if let Some(d_addr) = link("Data.Delay") {
        let d_ds = f.dataset(d_addr, "Data.Delay")?;
        let delays = f.read_numbers(&d_ds, "Data.Delay")?;
        if delays.iter().any(|v| !v.is_finite()) {
            return Err("Data.Delay holds values that are not numbers (NaN or infinity).".into());
        }
        if let Some(mx) = delays
            .iter()
            .map(|v| v.abs())
            .reduce(f64::max)
            .filter(|&mx| mx > 0.0)
        {
            return Err(format!("Data.Delay holds separate delays (up to {} samples) with time-aligned responses. Soundstage imports files that keep the time of arrival inside the impulse responses, as most measured sets do.", mx));
        }
    }

    let ir = f.read_numbers(&ir_ds, "Data.IR")?;
    if ir.iter().any(|v| !v.is_finite()) {
        return Err("Data.IR holds values that are not numbers (NaN or infinity).".into());
    }
    Ok(Sofa {
        ir,
        measurements: m as usize,
        taps: n as usize,
        positions,
        rate,
        position_type: if cartesian {
            "cartesian".into()
        } else {
            "spherical".into()
        },
        meta,
    })
}

/// Profile metadata suggested from the file's attributes: only what the file states.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Suggested {
    pub name: String,
    pub dataset: String,
    pub subject: String,
    pub licence: String,
    pub attribution: String,
}

pub fn suggest(meta: &SofaMeta, file_stem: &str) -> Suggested {
    let short = |s: &str| s.chars().count() <= 60;
    let combined = [meta.database.as_str(), meta.listener.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ");
    let name = if !meta.title.is_empty() && short(&meta.title) {
        meta.title.clone()
    } else if !combined.is_empty() && short(&combined) {
        combined
    } else {
        file_stem.to_string()
    };
    let attribution = [meta.references.as_str(), meta.organization.as_str()]
        .iter()
        .filter(|s| !s.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(". ");
    Suggested {
        name,
        dataset: meta.database.clone(),
        subject: meta.listener.clone(),
        licence: meta.license.clone(),
        attribution,
    }
}

#[cfg(test)]
mod tests;
