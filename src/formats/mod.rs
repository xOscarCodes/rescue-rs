use crate::*;
pub(crate) fn signatures() -> Vec<Signature> {
    vec![]
}
pub(crate) fn probe(_key: &str, _v: &View<'_>) -> io::Result<Option<Extent>> {
    Ok(None)
}
