//! Build-time adapter for the same data-only Hugeicons decoder used on canvas.
use std::io::{self, BufRead, Write};
#[path = "../../crates/engine/src/icons_hugeicons.rs"]
mod hugeicons;

fn is_name(s: &str) -> bool {
    (1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn main() -> io::Result<()> {
    let mut records = io::stdin().lock().split(0);
    let mut output = io::stdout().lock();
    while let Some(path) = records.next() {
        let path = path?;
        let bytes = records.next().ok_or(io::ErrorKind::UnexpectedEof)??;
        if let Some(name) = hugeicons::place(&String::from_utf8_lossy(&path)) {
            let svg = hugeicons::svg(&bytes).ok_or(io::ErrorKind::InvalidData)?;
            write!(output, "{name}\0{svg}\0")?;
        }
    }
    Ok(())
}
