//! Compressed answers: a site's generated pages and torrent files sent with a
//! `Content-Encoding`, well-formed or broken in one of the ways a client meets. The mock sends
//! the site's encoding whatever the request's `Accept-Encoding` says, as a server that ignores it
//! does; the log shows what the client asked for.

use std::io::Write;

use serde::{Deserialize, Serialize};

/// How a site's pages are encoded. Each case is one way a site may send a body.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    /// `gzip`, `Content-Length` of the compressed bytes.
    Gzip,
    /// `gzip` in chunked transfer (no `Content-Length`).
    GzipChunked,
    /// `gzip` whose header carries a file name, a comment and an extra field (FNAME, FCOMMENT,
    /// FEXTRA, FHCRC unset), as some servers' gzip modules write.
    GzipNamed,
    /// `x-gzip`, the older name (RFC 9110 8.4.1.3: equivalent to `gzip`).
    XGzip,
    /// `GZIP`: the name in capitals (codings are case-insensitive).
    GzipUpper,
    /// `br`.
    Br,
    /// `deflate` as RFC 9110 says: a zlib stream (RFC 1950).
    Deflate,
    /// `deflate` as some servers send it: raw deflate data (RFC 1951) without the zlib wrapper.
    DeflateRaw,
    /// `gzip, br`: gzip applied first, then brotli.
    GzipBr,
    /// `identity`, the body as it is.
    Identity,
    /// `zstd` on the body as it is: a coding the client did not ask for and the bytes not
    /// actually in it (does the client pass the bytes through or refuse the coding?).
    UnknownLabel,
    /// `gzip` on the body as it is (a server that labels a plain body).
    GzipPlain,
    /// `gzip` whose deflate data is damaged in the middle.
    GzipCorrupt,
    /// `gzip` cut in half (the HTTP framing is whole: `Content-Length` of the half).
    GzipTruncated,
    /// `gzip` with a wrong CRC-32 in its trailer.
    GzipBadCrc,
    /// `gzip` followed by bytes that are not a gzip member.
    GzipTrailing,
    /// `gzip` as two members, each half of the body (RFC 1952 2.2: a gzip file may hold several).
    GzipMulti,
    /// `br` cut in half.
    BrTruncated,
}

impl Encoding {
    /// The `Content-Encoding` value sent.
    pub fn header(self) -> &'static str {
        match self {
            Self::Gzip
            | Self::GzipChunked
            | Self::GzipNamed
            | Self::GzipPlain
            | Self::GzipCorrupt
            | Self::GzipTruncated
            | Self::GzipBadCrc
            | Self::GzipTrailing
            | Self::GzipMulti => "gzip",
            Self::XGzip => "x-gzip",
            Self::GzipUpper => "GZIP",
            Self::Br | Self::BrTruncated => "br",
            Self::Deflate | Self::DeflateRaw => "deflate",
            Self::GzipBr => "gzip, br",
            Self::Identity => "identity",
            Self::UnknownLabel => "zstd",
        }
    }

    /// Whether the body goes in chunked transfer instead of with a `Content-Length`.
    pub fn chunked(self) -> bool {
        self == Self::GzipChunked
    }

    /// The body as this case sends it.
    pub fn encode(self, plain: &[u8]) -> Vec<u8> {
        match self {
            Self::Gzip | Self::GzipChunked | Self::XGzip | Self::GzipUpper => gzip(plain),
            Self::GzipNamed => {
                let mut e = flate2::GzBuilder::new()
                    .filename("page.html")
                    .comment("made by the mock")
                    .extra(&b"MK\x02\x00ok"[..])
                    .write(Vec::new(), flate2::Compression::default());
                e.write_all(plain).expect("in memory");
                e.finish().expect("in memory")
            }
            Self::Br => br(plain),
            Self::Deflate => {
                let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(plain).expect("in memory");
                e.finish().expect("in memory")
            }
            Self::DeflateRaw => {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(plain).expect("in memory");
                e.finish().expect("in memory")
            }
            Self::GzipBr => br(&gzip(plain)),
            Self::Identity | Self::UnknownLabel | Self::GzipPlain => plain.to_vec(),
            Self::GzipCorrupt => {
                let mut g = gzip(plain);
                let (mid, end) = (g.len() / 2, g.len() - 8);
                for b in &mut g[mid..(mid + 16).min(end)] {
                    *b ^= 0xA5;
                }
                g
            }
            Self::GzipTruncated => {
                let g = gzip(plain);
                g[..g.len() / 2].to_vec()
            }
            Self::GzipBadCrc => {
                let mut g = gzip(plain);
                let at = g.len() - 8;
                g[at] ^= 0xFF;
                g
            }
            Self::GzipTrailing => {
                let mut g = gzip(plain);
                g.extend_from_slice(b"\r\n<!-- not gzip -->\r\n");
                g
            }
            Self::GzipMulti => {
                let half = plain.len() / 2;
                let mut g = gzip(&plain[..half]);
                g.extend_from_slice(&gzip(&plain[half..]));
                g
            }
            Self::BrTruncated => {
                let b = br(plain);
                b[..b.len() / 2].to_vec()
            }
        }
    }
}

pub fn gzip(plain: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(plain).expect("in memory");
    e.finish().expect("in memory")
}

/// Brotli at quality 5 and a 4 MB window (`lgwin` 22), common server settings.
pub fn br(plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut w = brotli::CompressorWriter::new(&mut out, 4096, 5, 22);
        w.write_all(plain).expect("in memory");
    }
    out
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn well_formed_cases_decode_to_the_page() {
        let page = b"<html><body>a page, a page, a page, a page</body></html>".repeat(50);
        let gunzip = |b: &[u8]| {
            let mut out = Vec::new();
            flate2::read::MultiGzDecoder::new(b).read_to_end(&mut out).expect("gzip");
            out
        };
        let unbr = |b: &[u8]| {
            let mut out = Vec::new();
            brotli::Decompressor::new(b, 4096).read_to_end(&mut out).expect("br");
            out
        };
        for e in [Encoding::Gzip, Encoding::GzipNamed, Encoding::XGzip, Encoding::GzipMulti] {
            assert_eq!(gunzip(&e.encode(&page)), page, "{e:?}");
        }
        assert_eq!(unbr(&Encoding::Br.encode(&page)), page);
        assert_eq!(gunzip(&unbr(&Encoding::GzipBr.encode(&page))), page);
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(&Encoding::Deflate.encode(&page)[..]).read_to_end(&mut out).expect("zlib");
        assert_eq!(out, page);
    }
}
