pub fn parse(size: &str) -> Option<u64> {
    let last = size.len().checked_sub(1)?;
    let (digits, shift) = match size.as_bytes()[last].to_ascii_uppercase() {
        b'K' => (&size[..last], 10),
        b'M' => (&size[..last], 20),
        b'G' => (&size[..last], 30),
        _ => (size, 0),
    };
    digits.parse::<u64>().ok()?.checked_mul(1 << shift)
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["K", "M", "G", "T"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1}{}", UNITS[unit])
}
