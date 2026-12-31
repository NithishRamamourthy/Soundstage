//! `TrackIR.exe`: some games only look for head tracking while a program of this name runs,
//! as opentrack found. It does nothing and ends with the engine, which holds its input open.
#![windows_subsystem = "windows"]

fn main() {
    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
}
