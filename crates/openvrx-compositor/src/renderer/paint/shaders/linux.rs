//! Compiled beforehand.

use std::sync::Arc;

use super::Program;

/// Every program as the graphics driver takes it.
pub struct Compiled;

impl Compiled {
    /// They are part of this program.  The error is for systems that compile
    /// them.
    pub fn get() -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self))
    }

    /// The code of a program.
    pub fn code(&self, program: Program) -> &'static [u8] {
        found(program).1
    }

    /// What its function is called.
    pub fn entry(&self, program: Program) -> &'static str {
        found(program).0
    }
}

fn found(program: Program) -> (&'static str, &'static [u8]) {
    Program::ALL.iter().find(|(p, ..)| *p == program).map_or(("", &[]), |(_, entry, code)| (entry, code))
}
