use super::*;

/// Bytes no compressor shrinks (xorshift64*).
fn noise(n: usize, mut s: u64) -> Vec<u8> {
    (0..n)
        .map(|_| {
            s ^= s >> 12;
            s ^= s << 25;
            s ^= s >> 27;
            (s.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8
        })
        .collect()
}

/// Text-like data with repeats near and far: lines from a small vocabulary, numbers, a block of
/// noise now and then, runs of one byte.
fn mixed(n: usize) -> Vec<u8> {
    let words = ["release", "1080p", "WEB-DL", "x264", "S01E02", "indexer", "magnet:?xt=urn:btih:", "seeders", "\"title\": ", "2026-11-19T06:00:00Z"];
    let mut out = Vec::with_capacity(n);
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    while out.len() < n {
        s = s.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        match s >> 60 {
            0 => out.extend_from_slice(&noise(300, s)),
            1 => out.extend(std::iter::repeat_n((s >> 8) as u8, 600)),
            _ => {
                for k in 0..6 {
                    out.extend_from_slice(words[((s >> (8 * k)) % words.len() as u64) as usize].as_bytes());
                    out.push(b' ');
                }
                out.extend_from_slice(format!("{}\n", (s >> 20) % 100_000).as_bytes());
            }
        }
    }
    out.truncate(n);
    out
}

/// Inflated by dredgr's decoder and by miniz_oxide's, both give `data` back.
fn round_trip(data: &[u8]) -> Vec<u8> {
    let z = deflate(data);
    assert_eq!(crate::decode::inflate_raw(&z, data.len()).expect("dredgr inflates it"), data);
    assert_eq!(miniz_oxide::inflate::decompress_to_vec(&z).expect("miniz_oxide inflates it"), data);
    z
}

#[test]
fn what_it_deflates_inflates_to_the_same_bytes() {
    round_trip(b"");
    round_trip(b"a");
    round_trip(b"ab");
    round_trip(b"abcabcabcabcabc");
    round_trip(&(0..=255u8).collect::<Vec<_>>());
    // One byte over and over: matches of 258, distance 1.
    round_trip(&[0; 100_000]);
    // Noise: no matches, every block's literals.
    let n = noise(200_000, 7);
    let z = round_trip(&n);
    assert!(z.len() < n.len() + n.len() / 100, "noise grows by under 1%: {} to {}", n.len(), z.len());
    // A repeat exactly the window's length back, and one a byte further (out of reach).
    let mut far = noise(WINDOW, 3);
    far.extend_from_slice(&far.clone()[..1000]);
    round_trip(&far);
    let mut beyond = noise(WINDOW + 1, 4);
    beyond.extend_from_slice(&beyond.clone()[..1000]);
    round_trip(&beyond);
    round_trip(&mixed(3 * PIECE + 12_345));
}

/// Written in pieces of any size, the stream is the one written whole: matches never depend on
/// where a piece ended, the window slid away holds nothing a match could reach.
#[test]
fn pieces_give_the_same_stream_as_the_whole() {
    let data = mixed(PIECE + 3 * WINDOW + 777);
    let whole = deflate(&data);
    for piece in [1, 257, 4096, WINDOW + 1, PIECE + 1] {
        let mut d = Deflater::new();
        let mut out = Vec::new();
        for p in data.chunks(piece.min(data.len())).take(if piece == 1 { 5000 } else { usize::MAX }) {
            d.write(p);
            out.append(d.output());
        }
        if piece == 1 {
            d.write(&data[5000..]);
        }
        out.extend_from_slice(&d.finish());
        assert!(out == whole, "pieces of {piece} bytes");
    }
}

/// As small as zlib's default level (miniz_oxide's level 6) within 3%, on text and on data
/// shaped like a store's pages.
#[test]
fn compresses_about_as_well_as_zlibs_default_level() {
    let text = include_bytes!("../openapi.json");
    for (what, data) in [("openapi.json", text.to_vec()), ("mixed", mixed(2 << 20))] {
        let (ours, miniz) = (round_trip(&data).len(), miniz_oxide::deflate::compress_to_vec(&data, 6).len());
        assert!(ours * 100 <= miniz * 103, "{what}: {ours} bytes against miniz_oxide's {miniz}");
    }
}

#[test]
fn length_and_distance_codes_cover_their_ranges() {
    for len in MIN_MATCH..=MAX_MATCH {
        let c = len_code(len);
        let base = usize::from(LEN_BASE[c]);
        assert!(base <= len && len - base < 1 << LEN_EXTRA[c], "length {len}: code {c}");
    }
    for dist in 1..=WINDOW {
        let c = dist_code(dist);
        let base = usize::from(DIST_BASE[c]);
        assert!(base <= dist && dist - base < 1 << DIST_EXTRA[c], "distance {dist}: code {c}");
    }
}

/// Codes are complete and within their limit, also where Huffman's would be far longer.
#[test]
fn code_lengths_are_complete_and_limited() {
    let kraft = |len: &[u8], limit: u32| len.iter().filter(|&&l| l != 0).map(|&l| 1u64 << (limit - u32::from(l))).sum::<u64>();
    // Fibonacci frequencies make a Huffman code as deep as the symbols are many.
    let mut fib = vec![1u32, 1];
    while fib.len() < 30 {
        fib.push(fib[fib.len() - 1] + fib[fib.len() - 2]);
    }
    for (freq, limit) in [(fib.clone(), 15), (fib[..19].to_vec(), 7), (vec![5; 286], 15), (vec![0, 0, 9], 15), (vec![0; 30], 15), (vec![1, 1000, 1], 7)] {
        let len = lengths(&freq, limit);
        assert!(len.iter().all(|&l| usize::from(l) <= limit), "{freq:?}: {len:?}");
        assert!(freq.iter().zip(&len).all(|(&f, &l)| f == 0 || l > 0), "every symbol used has a code");
        assert_eq!(kraft(&len, limit as u32), 1 << limit, "{freq:?}: {len:?} is not complete");
        assert!(len.iter().filter(|&&l| l != 0).count() >= 2);
    }
    // Rarer symbols never get shorter codes.
    let len = lengths(&fib, 15);
    assert!(len.windows(2).all(|w| w[0] >= w[1]), "{len:?}");
}

#[test]
fn runs_of_lengths_spell_the_lengths() {
    let lens: Vec<u8> = [vec![0; 140], vec![8; 13], vec![0; 2], vec![5], vec![0; 10], vec![7; 4]].concat();
    let mut back = Vec::new();
    for (s, x) in runs(&lens) {
        match s {
            16 => back.extend(std::iter::repeat_n(*back.last().expect("a length before"), usize::from(x) + 3)),
            17 => back.extend(std::iter::repeat_n(0, usize::from(x) + 3)),
            18 => back.extend(std::iter::repeat_n(0, usize::from(x) + 11)),
            l => back.push(l),
        }
    }
    assert_eq!(back, lens);
}

/// A gzip member as the native API sends it (D-379) reads back whole with another decoder
/// (flate2's) and with dredgr's own, its CRC and length checked by both.
#[test]
fn gzip_members_read_back() {
    use std::io::Read as _;
    for data in [Vec::new(), b"{}".to_vec(), mixed(70_000), noise(5_000, 7)] {
        let member = gzip(&data);
        assert_eq!(&member[..3], &[0x1f, 0x8b, 8]);
        let mut back = Vec::new();
        flate2::read::GzDecoder::new(&member[..]).read_to_end(&mut back).expect("a gzip member");
        assert_eq!(back, data);
        let mut h = vec![("content-encoding".to_string(), "gzip".to_string())];
        assert_eq!(crate::decode::decode(&mut h, member, 1 << 20).expect("ours reads it"), data);
    }
}
