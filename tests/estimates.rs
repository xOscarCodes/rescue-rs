use rescue::{Cancel, Event, Options, run};
use std::io::{self, Write};

#[test]
fn padding_before_a_real_file_is_not_a_dovecot_message() -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(&vec![0; 81920])?;
    file.write_all(b"P1\n# plain\n3 2\n011\n1 0 1\n")?;
    for selected in [vec!["dovecot", "pnm"], vec!["dovecot"]] {
        let opts = Options {
            extended: true,
            formats: selected.iter().map(|k| k.to_string()).collect(),
            ..Options::default()
        };
        let mut matches = vec![];
        let stats = run(file.path(), None, &opts, &Cancel::default(), |e| {
            if let Event::Found(f) = e {
                matches.push(f.extension)
            }
        })?;
        assert_eq!(stats.files + stats.rejected, stats.candidates);
        assert_eq!(
            matches,
            vec![if selected.len() == 1 {
                "dovecot"
            } else {
                "pbm"
            }]
        );
    }
    Ok(())
}
