use crate::*;
use std::path::Path;
pub fn run(
    _image: &Path,
    _output: Option<&Path>,
    _opts: &Options,
    _cancel: &Cancel,
    _event: impl FnMut(Event),
) -> io::Result<Stats> {
    todo!()
}
