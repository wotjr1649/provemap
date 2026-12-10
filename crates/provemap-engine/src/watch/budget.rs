use crate::store::queue;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Payload {
    entries: usize,
    bytes: usize,
}

impl Payload {
    pub(crate) fn add(&mut self, entries: usize, bytes: usize) -> bool {
        if entries > queue::MAX_PATHS - self.entries || bytes > queue::MAX_BYTES - self.bytes {
            return false;
        }
        self.entries += entries;
        self.bytes += bytes;
        true
    }

    /// One normalization/classification probe at a time. Each owned component and path buffer is
    /// covered before allocation; the retained normalized path is separately charged.
    pub(crate) fn reserve_probe(self, path: &[u8], root_bytes: usize) -> bool {
        self.reserve_probe_with_bound(path, root_bytes, path.len())
    }

    pub(crate) fn reserve_probe_with_bound(
        self,
        path: &[u8],
        root_bytes: usize,
        path_bytes: usize,
    ) -> bool {
        #[cfg(test)]
        crate::watch::trace::reserved(path.len().max(path_bytes));
        let components = path.iter().filter(|b| **b == b'/' || **b == b'\\').count() + 1;
        // Includes confined probes' absolute and verbatim names, native path buffers and folds.
        let bytes = 24 * (path.len().max(path_bytes) + root_bytes + 64);
        self.with_probe(16 + 2 * components, bytes)
    }

    fn with_probe(mut self, entries: usize, bytes: usize) -> bool {
        self.add(entries, bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_limit_covers_pending_retained_batch_and_owned_probe_copies() {
        let mut paths = Payload::default();
        assert!(paths.add(queue::MAX_PATHS - 2, 0));
        assert!(paths.with_probe(2, 0));
        assert!(!paths.with_probe(3, 0));

        let mut bytes = Payload::default();
        assert!(bytes.add(1, queue::MAX_BYTES - 128));
        assert!(bytes.with_probe(2, 128));
        assert!(!bytes.with_probe(2, 129));
        assert!(bytes.add(1, 128));
        assert!(!bytes.add(1, 1));
    }
}
