//! The apps console's capture helper, its Windows half (DESIGN.md H1 to H6):
//! the window device (`device`), the capture of a window (`capture`), the
//! helper process in the console session (`helper`), the agent's side of it
//! (`manager`), files dropped on a window (`drop_files`, AC10), and the live
//! check (`probe`). The portable half is
//! `crate::appwin`.

pub mod capture;
pub mod console;
pub mod device;
mod drop_files;
pub mod helper;
mod late;
pub mod manager;
pub mod probe;
