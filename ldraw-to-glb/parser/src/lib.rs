//! Parser and geometry resolver for the LDraw file format.
//!
//! - [`parse`] turns the text of one file into an [`LdrawFile`].
//! - [`Library`] indexes an LDraw parts library on disk and loads files by reference name.
//! - [`resolve`] flattens a file and everything it references into plain geometry,
//!   applying transforms, colour inheritance and face winding (BFC).
//!
//! All coordinates produced by this crate are in LDraw space (LDU, -Y up).

pub mod colors;
pub mod library;
pub mod math;
pub mod parse;
pub mod resolve;

pub use colors::{Color, ColorTable, Finish};
pub use library::{FileSource, Library};
pub use math::{Transform, Vec3};
pub use parse::{parse, Bfc, Command, LdrawFile, Winding, EDGE_COLOR, MAIN_COLOR};
pub use resolve::{resolve, ColorSlot, Geometry, Line, OptionalLine, Triangle};
