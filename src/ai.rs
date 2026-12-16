//! Optional offline nearest-centroid classifier. Predictions only annotate results.
//! The model stores class labels and normalized byte distributions, never sample paths.
use crate::*;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};

const PREFIX: u64 = 65536;
const MAX_MODEL: u64 = 2 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Prediction {
    pub label: String,
    /// Cosine similarity to the closest centroid, not a probability.
    pub similarity: f64,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Model {
    version: u32,
    centroids: BTreeMap<String, Vec<f64>>,
}
fn normalized(mut counts: Vec<f64>) -> Vec<f64> {
    let norm = counts.iter().map(|x| x * x).sum::<f64>().sqrt();
    if norm > 0.0 {
        counts.iter_mut().for_each(|v| *v /= norm)
    }
    counts
}
fn features(r: impl Read) -> io::Result<Vec<f64>> {
    let mut buf = Vec::new();
    r.take(PREFIX).read_to_end(&mut buf)?;
    if buf.is_empty() {
        return Err(invalid("empty training sample"));
    }
    let mut hist = vec![0.; 256];
    for b in buf {
        hist[b as usize] += 1.;
    }
    Ok(normalized(hist))
}
fn valid_label(s: &str) -> bool {
    (1..=48).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}
impl Model {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        if !path.metadata()?.is_file() {
            return Err(invalid("model must be a regular file"));
        }
        let f = File::open(path)?;
        if !f.metadata()?.is_file() || f.metadata()?.len() > MAX_MODEL {
            return Err(invalid("invalid model file or too large"));
        }
        let m: Self = serde_json::from_reader(io::BufReader::new(f.take(MAX_MODEL)))?;
        if m.version != 1
            || !(2..=128).contains(&m.centroids.len())
            || m.centroids.iter().any(|(k, v)| {
                !valid_label(k)
                    || v.len() != 256
                    || v.iter().any(|&x| !(0.0..=1.0).contains(&x))
                    || (v.iter().map(|x| x * x).sum::<f64>() - 1.).abs() > 1e-6
            })
        {
            return Err(invalid("invalid centroid model"));
        }
        Ok(m)
    }
    pub(crate) fn predict(&self, r: impl Read) -> io::Result<Prediction> {
        let x = features(r)?;
        self.centroids
            .iter()
            .map(|(k, v)| Prediction {
                label: k.clone(),
                similarity: x.iter().zip(v).map(|(a, b)| a * b).sum::<f64>().min(1.),
            })
            .max_by(|a, b| a.similarity.total_cmp(&b.similarity))
            .ok_or_else(|| invalid("model has no labels"))
    }
}
/// Train on one directory per label, with a set of nonempty example files inside.
/// Returns the number of classes. The destination model file must be new.
pub fn train(samples: &Path, destination: &Path) -> io::Result<usize> {
    train_with_cancel(samples, destination, &Cancel::default())
}
/// Stop between samples and check cancellation before publishing a new model.
pub fn train_with_cancel(samples: &Path, destination: &Path, cancel: &Cancel) -> io::Result<usize> {
    cancel.check()?;
    let mut centroids = BTreeMap::new();
    for item in fs::read_dir(samples)? {
        cancel.check()?;
        let item = item?;
        let meta = item.path().symlink_metadata()?;
        if !meta.is_dir() || is_link(&meta) {
            continue;
        }
        let label = item
            .file_name()
            .into_string()
            .map_err(|_| invalid("invalid label"))?;
        if !valid_label(&label) || centroids.len() >= 128 {
            return Err(invalid(
                "use up to 128 ASCII labels of 1-48 letters, numbers, underscores or dashes",
            ));
        }
        let mut sum = vec![0.; 256];
        let mut has_samples = false;
        for sample in fs::read_dir(item.path())? {
            cancel.check()?;
            let e = sample?;
            let meta = e.path().symlink_metadata()?;
            if !meta.is_file() || is_link(&meta) {
                continue;
            }
            let x = features(File::open(e.path())?)?;
            for (a, b) in sum.iter_mut().zip(x) {
                *a += b
            }
            has_samples = true;
        }
        if !has_samples {
            return Err(invalid(format!("empty class {label}")));
        }
        centroids.insert(label, normalized(sum));
    }
    let n = centroids.len();
    if n < 2 {
        return Err(invalid("need at least two class folders"));
    }
    let model = Model {
        version: 1,
        centroids,
    };
    let mut out = tempfile::NamedTempFile::new_in(
        destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new(".")),
    )?;
    out.write_all(&serde_json::to_vec(&model)?)?;
    out.as_file().sync_all()?;
    cancel.check()?;
    out.persist_noclobber(destination).map_err(|e| e.error)?;
    Ok(n)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn learned_labels() -> io::Result<()> {
        let d = tempfile::tempdir()?;
        for k in ["alpha", "beta"] {
            fs::create_dir(d.path().join(k))?;
            fs::write(d.path().join(k).join("example"), k.as_bytes().repeat(10))?;
        }
        let p = d.path().join("model");
        assert_eq!(train(d.path(), &p)?, 2);
        assert_eq!(Model::open(&p)?.predict(&b"alpha"[..])?.label, "alpha");
        assert!(train(d.path(), &p).is_err());
        Ok(())
    }
}
