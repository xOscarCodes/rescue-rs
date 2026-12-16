use crate::*;
pub(crate) fn list(_extended: bool) -> Vec<Format> {
    vec![]
}
pub(crate) fn signatures(_options: &Options) -> io::Result<Vec<Signature>> {
    Ok(formats::signatures())
}
