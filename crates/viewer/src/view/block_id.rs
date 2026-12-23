use std::fmt;

/// Names a block by its path: `3.0.2` is the third block of the first item of the fourth block.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BlockId(Box<[usize]>);

impl BlockId {
    #[must_use]
    pub fn root(index: usize) -> Self {
        Self(Box::new([index]))
    }

    #[must_use]
    pub fn child(&self, index: usize) -> Self {
        Self(self.0.iter().copied().chain([index]).collect())
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, part) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            write!(f, "{part}")?;
        }
        Ok(())
    }
}
