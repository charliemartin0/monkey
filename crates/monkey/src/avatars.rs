pub const PORTRAITS: [&[u8]; 12] = [
    include_bytes!("../assets/avatars/monkey-01.png"),
    include_bytes!("../assets/avatars/monkey-02.png"),
    include_bytes!("../assets/avatars/monkey-03.png"),
    include_bytes!("../assets/avatars/monkey-04.png"),
    include_bytes!("../assets/avatars/monkey-05.png"),
    include_bytes!("../assets/avatars/monkey-06.png"),
    include_bytes!("../assets/avatars/monkey-07.png"),
    include_bytes!("../assets/avatars/monkey-08.png"),
    include_bytes!("../assets/avatars/monkey-09.png"),
    include_bytes!("../assets/avatars/monkey-10.png"),
    include_bytes!("../assets/avatars/monkey-11.png"),
    include_bytes!("../assets/avatars/monkey-12.png"),
];

pub fn portrait_index(id: &str) -> usize {
    let hash = id.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    (hash % PORTRAITS.len() as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::{PORTRAITS, portrait_index};

    #[test]
    fn default_portraits_are_stable_and_valid() {
        for id in ["quality-lead", "jo", "py-lines", "Вероника", ""] {
            assert!(portrait_index(id) < PORTRAITS.len());
            assert_eq!(portrait_index(id), portrait_index(id));
        }
        assert_ne!(portrait_index("quality-lead"), portrait_index("jo"));
        assert!(PORTRAITS.iter().all(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n")));
    }
}
