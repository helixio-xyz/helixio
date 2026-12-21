use super::{Tape, TapeData, Taped};
impl<T: Taped> TapeData<T> {
    // Bulk writers may optimistically write even a passive operand. Check their
    // full reservation before taking a pointer into the operation buffer.
    #[cold]
    fn fail_append(&mut self, edges: usize) -> bool {
        let extra_edges = edges.saturating_sub(self.operations.capacity() - self.operations.len());
        let extra_slot = usize::from(self.statements.len() == self.statements.capacity());
        self.shortfall = Some(
            self.memory_bytes().saturating_add(
                extra_edges
                    .div_ceil(2)
                    .max(extra_slot)
                    .saturating_mul(4 + size_of::<T>() + 2 * size_of::<super::Operation<T>>()),
            ),
        );
        false
    }
    pub(super) fn fits(&mut self, edges: usize) -> bool {
        if self.shortfall.is_some() {
            return false;
        }
        if self.statements.len() == self.statements.capacity()
            || edges > self.operations.capacity() - self.operations.len()
        {
            return self.fail_append(edges);
        }
        true
    }
}

impl Tape<f64> {
    pub(crate) fn fixed(bytes: usize) -> Result<Self, usize> {
        let unit = 4 + 8 + 2 * size_of::<super::Operation<f64>>();
        let n = (bytes.saturating_sub(4) / unit).min(Self::MAX_VARIABLES as usize);
        if n == 0 {
            return Err(4 + unit);
        }
        let mut t = Self::with_capacity(0, 0);
        t.statements.try_reserve_exact(n).map_err(|_| usize::MAX)?;
        t.operations
            .try_reserve_exact(2 * n)
            .map_err(|_| usize::MAX)?;
        t.derivatives.try_reserve_exact(n).map_err(|_| usize::MAX)?;
        if t.memory_bytes() > bytes {
            return Err(t.memory_bytes());
        }
        t.bounded = true;
        Ok(t)
    }
    pub(crate) fn shortfall(&self) -> Option<usize> {
        self.shortfall
    }
}
