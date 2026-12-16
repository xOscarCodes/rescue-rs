use crate::*;
use std::path::Path;
pub struct Verification;
pub fn verify(_dir: &Path) -> io::Result<Verification> {
    todo!()
}
pub(crate) struct Output;
impl Output {
    pub fn new(_dst: Option<&Path>, _opts: &Options) -> io::Result<Self> {
        Ok(Self)
    }
    pub fn publish(
        &mut self,
        _v: &View<'_>,
        _offset: u64,
        _extent: &Extent,
    ) -> io::Result<Finding> {
        todo!()
    }
    pub fn finish(&mut self, _stats: &Stats) -> io::Result<()> {
        Ok(())
    }
}
