//! JSON forms of the protocol types, which do not know serde themselves.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use slm_protocol::{DateTime, Flags, Range, Response, Sample, Session, Weighting};

pub mod flags {
    use super::*;

    pub fn serialize<S: Serializer>(f: &Flags, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u8(f.to_byte())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Flags, D::Error> {
        u8::deserialize(d).map(Flags::from_byte)
    }
}

/// Defines a module for an optional value that is written as text.
macro_rules! text {
    ($module:ident, $type:ty, $write:expr, $values:expr) => {
        pub mod $module {
            use super::*;

            pub fn serialize<S: Serializer>(v: &Option<$type>, s: S) -> Result<S::Ok, S::Error> {
                v.map($write).serialize(s)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<$type>, D::Error> {
                let Some(text) = Option::<String>::deserialize(d)? else { return Ok(None) };
                let values: Vec<$type> = $values;
                let known: Vec<String> = values.iter().map(|v| $write(*v)).collect();
                match known.iter().position(|k| *k == text) {
                    Some(i) => Ok(Some(values[i])),
                    None => Err(D::Error::custom(format!(
                        "`{text}` is not one of {}",
                        known.join(", ")
                    ))),
                }
            }
        }
    };
}

text!(weighting, Weighting, |w: Weighting| w.as_str().to_owned(), vec![Weighting::A, Weighting::C]);
text!(
    response,
    Response,
    |r: Response| r.as_str().to_owned(),
    vec![Response::Fast, Response::Slow]
);
text!(range, Range, super::range_text, (0..=4).filter_map(Range::new).collect());

pub fn range_text(r: Range) -> String {
    r.limits().map_or_else(|| "unknown".into(), |(low, high)| format!("{low}-{high}"))
}

#[derive(Serialize, Deserialize)]
struct SessionJson {
    flags: u8,
    start: Option<i64>,
    interval_s: u8,
    samples: Vec<u16>,
}

pub mod sessions {
    use super::*;

    pub fn serialize<S: Serializer>(list: &[Session], s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(list.iter().map(|x| SessionJson {
            flags: x.flags.to_byte(),
            start: x.start.map(DateTime::to_seconds),
            interval_s: x.interval_s,
            samples: x.samples.iter().map(|v| v.0).collect(),
        }))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Session>, D::Error> {
        let list = Vec::<SessionJson>::deserialize(d)?;
        Ok(list
            .into_iter()
            .map(|x| Session {
                flags: Flags::from_byte(x.flags),
                start: x.start.map(DateTime::from_seconds),
                interval_s: x.interval_s,
                samples: x.samples.into_iter().map(Sample).collect(),
            })
            .collect())
    }
}
