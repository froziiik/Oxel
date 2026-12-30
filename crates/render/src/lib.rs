//! GitHub HTML and diffs, turned into plain data that views draw.

pub mod archive;
pub mod compare;
pub mod diff;
pub mod files;
pub mod html;
pub mod junit;
pub mod links;
pub mod map;
pub mod math;
pub mod mermaid;
pub mod paths;
mod preview;
pub mod reshape;
pub mod stl;
pub mod svg;
pub mod swatch;
pub mod tabs;
pub mod tasks;

pub use preview::preview;
