//! The apps console's capture helper, its Windows half (DESIGN.md H1 to H6):
//! the window device (`device`), the capture of a window (`capture`), the
//! helper process in the console session (`helper`), the agent's side of it
//! (`manager`), and the live check (`probe`). The portable half is
//! `crate::appwin`.

pub mod capture;
pub mod console;
pub mod device;
pub mod helper;
mod late;
pub mod manager;
pub mod probe;
