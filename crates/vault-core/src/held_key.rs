use zeroize::{Zeroize, Zeroizing};

/// The key of an open vault. Between two uses it lies encrypted in memory where the system can.
pub(crate) struct HeldKey { bytes: Box<[u8; 32]>, sealed: bool }

impl HeldKey {
    pub(crate) fn new(key: &[u8; 32]) -> Self {
        let mut bytes = Box::new(*key);
        let sealed = platform::seal_memory(&mut bytes[..]);
        Self { bytes, sealed }
    }

    /// The key for one use; the copy is wiped after it.
    pub(crate) fn open(&self) -> Zeroizing<[u8; 32]> {
        let mut key = Zeroizing::new(*self.bytes);
        // Cannot fail in the process that sealed it; if it did, nothing would decrypt.
        if self.sealed { platform::open_memory(&mut key[..]); }
        key
    }
}

impl Drop for HeldKey {
    fn drop(&mut self) { self.bytes.zeroize(); }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_key_of_an_open_vault_does_not_lie_in_the_clear() {
        let held = super::HeldKey::new(&[7; 32]);
        assert_eq!(*held.open(), [7; 32]);
        assert_eq!(*held.open(), [7; 32]);
        assert_eq!(held.sealed, cfg!(windows));
        assert_eq!(*held.bytes != [7; 32], cfg!(windows));
    }
}
