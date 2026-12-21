use super::{Adjoint, TapeData, Taped, fresh_id};

/// A completed prefix on one recording. A rewind invalidates all later marks,
/// even when a replacement suffix occupies the same storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    recording: u64,
    generation: u64,
    count: usize,
    end: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// A rejected prefix or seed leaves the graph unchanged.
pub enum PositionError {
    /// Foreign, expired or discarded boundary.
    InvalidPosition,
    /// The seeded handle is not live in this suffix.
    InvalidSuffixSeed,
}

impl std::fmt::Display for PositionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "QAD tape position failed: {self:?}")
    }
}

impl std::error::Error for PositionError {}

impl<T: Taped> TapeData<T> {
    #[inline]
    pub(in crate::qad::tape) fn generation(&self, slot: u32) -> u64 {
        if self.branch == 0 {
            self.epoch
        } else {
            self.generations[slot as usize]
        }
    }
}

impl TapeData<f64> {
    fn boundary(&self, count: usize) -> Position {
        Position {
            recording: self.epoch,
            generation: if count == 0 {
                self.epoch
            } else {
                self.generation((count - 1) as u32)
            },
            count,
            end: self.statements[count],
        }
    }

    /// Mark the end of the current recording, including an empty recording.
    pub fn position(&self) -> Position {
        self.boundary(self.statement_count())
    }

    fn validate_position(&self, p: Position) -> Result<(), PositionError> {
        if p.count > self.statement_count() || self.boundary(p.count) != p {
            return Err(PositionError::InvalidPosition);
        }
        Ok(())
    }

    /// Discard the suffix and all seeds. Prefix handles remain live.
    /// Raw slot numbers in the suffix may be immediately reused.
    pub fn rewind_to(&mut self, p: Position) -> Result<(), PositionError> {
        self.validate_position(p)?;
        let branch = fresh_id();
        self.generations.resize(p.count, self.epoch);
        self.branch = branch;
        self.statements.truncate(p.count + 1);
        self.operations.truncate(p.end as usize);
        self.edge_tangents.truncate(p.end as usize);
        self.derivatives.clear();
        Ok(())
    }

    /// Reverse only the suffix into fresh scratch. Seeds must belong to the
    /// suffix. The returned vector includes every prefix slot, in slot order.
    /// Neither stored adjoints nor graph are changed.
    ///
    /// ```
    /// use helixrs::qad::{Adjoint,Tape};
    /// let mut tape=Tape::empty();
    /// let _recording=tape.record();
    /// let x=Adjoint::independent(2.,&mut tape);
    /// let u=x*x;
    /// let mark=tape.position();
    /// let y=u*x+x;
    /// let bars=tape.sweep_to(mark,&[(y,1.)]).unwrap();
    /// assert_eq!(bars,[5.,2.]);
    /// tape.rewind_to(mark).unwrap();
    /// for (slot,bar) in bars.into_iter().enumerate(){tape.set_adjoint(slot as u32,bar);}
    /// tape.sweep();
    /// assert_eq!(x.adjoint(&tape),13.);
    /// ```
    pub fn sweep_to(
        &self,
        p: Position,
        seeds: &[(Adjoint<f64>, f64)],
    ) -> Result<Vec<f64>, PositionError> {
        self.validate_position(p)?;
        let n = self.statement_count();
        let mut bars = vec![0.; n];
        for &(v, w) in seeds {
            if !v.is_live(self) || (v.slot as usize) < p.count {
                return Err(PositionError::InvalidSuffixSeed);
            }
            bars[v.slot as usize] += w;
        }
        if n > p.count {
            self.sweep_span::<false>(n - 1, p.count, &mut bars, 0, &mut 0);
        }
        bars.truncate(p.count);
        Ok(bars)
    }
}
