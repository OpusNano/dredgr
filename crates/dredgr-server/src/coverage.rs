//! How far each definition file is verified: the coverage record of the last
//! `cargo xtask corpus` run (`coverage/definitions.json`), compiled in by
//! `build.rs` and looked up by the SHA-1 of a file's text. A file the record does not hold (a
//! custom definition, an upstream one changed since the run) was never compared with Prowlarr: it
//! is at L0, which loading it shows.

mod record {
    include!(concat!(env!("OUT_DIR"), "/coverage.rs"));
}

/// A definition file's place on the coverage ladder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verification {
    /// 0 to 3: L0 loads, L1 caps equal Prowlarr's, L2 requests equal, L3 the releases read from a
    /// generated page equal.
    pub level: u8,
    /// The Prowlarr version the file was compared with; none when it never was.
    pub compared_with: Option<&'static str>,
    /// The differences from Prowlarr declared for it (`verify/EXPLAINED.toml`'s kinds).
    pub declared: Vec<&'static str>,
    /// Why the comparison stopped below the next level, as the run wrote it.
    pub stopped_by: Option<&'static str>,
}

/// The verification of the definition file whose text has SHA-1 `sha1` (a file the loader takes:
/// one it refuses is not looked up).
pub fn of(sha1: &[u8; 20]) -> Verification {
    match record::RECORD.binary_search_by(|r| r.0.cmp(sha1)) {
        Ok(i) => {
            let (_, level, mask, stop) = record::RECORD[i];
            Verification {
                level,
                compared_with: Some(record::PROWLARR),
                declared: record::DECLARED
                    .iter()
                    .enumerate()
                    .filter(|(b, _)| mask & (1 << b) != 0)
                    .map(|(_, w)| *w)
                    .collect(),
                stopped_by: (stop > 0).then(|| record::STOPPED[stop as usize - 1]),
            }
        }
        Err(_) => Verification { level: 0, compared_with: None, declared: Vec::new(), stopped_by: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORD: &str = include_str!("../../../coverage/definitions.json");

    fn sha1_of(hex: &str) -> [u8; 20] {
        let mut out = [0u8; 20];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex");
        }
        out
    }

    /// Every definition of the record the loader takes is found with its level, declared
    /// differences and reason, as the record says; nothing else is found.
    #[test]
    fn the_table_is_the_record() {
        let json: serde_json::Value = serde_json::from_str(RECORD).expect("record");
        let mut found = 0;
        for d in json["definitions"].as_array().expect("definitions") {
            let v = of(&sha1_of(d["sha1"].as_str().expect("sha1")));
            let id = d["id"].as_str().expect("id");
            if d["level"] == "none" {
                assert_eq!(v.compared_with, None, "{id}: refused, not in the table");
                continue;
            }
            found += 1;
            assert_eq!(format!("L{}", v.level), d["level"].as_str().expect("level"), "{id}");
            assert_eq!(v.compared_with, json["prowlarr"].as_str(), "{id}");
            let declared: Vec<&str> =
                d["declared"].as_array().expect("declared").iter().map(|w| w.as_str().expect("text")).collect();
            assert_eq!(v.declared, declared, "{id}");
            assert_eq!(v.stopped_by, d["stopped_by"].as_str(), "{id}");
        }
        assert_eq!(found, record::RECORD.len());
        assert!(found > 500, "the record holds the upstream definitions");
        let by_id = |id: &str| {
            json["definitions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|d| d["id"] == id)
                .map(|d| of(&sha1_of(d["sha1"].as_str().unwrap())))
                .expect(id)
        };
        assert_eq!(
            by_id("1337x"),
            Verification { level: 3, compared_with: Some(record::PROWLARR), declared: vec![], stopped_by: None }
        );
        assert_eq!((by_id("aftershock").level, by_id("aftershock").declared), (3, vec!["custom category order"]));
        assert_eq!(
            by_id("coastalcrew").stopped_by,
            Some("L3 page generated, but neither dredgr nor Prowlarr keeps a row of it")
        );
        assert_eq!(by_id("rainbowtracker").level, 2);
        assert_eq!(
            of(&dredgr_engine::sha1::sha1(b"id: custom\n")),
            Verification { level: 0, compared_with: None, declared: vec![], stopped_by: None }
        );
    }
}
