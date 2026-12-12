//! Tiện ích › Mã QR: makes QR codes from text, links, Wi-Fi networks, contacts, e-mails and phone
//! numbers. The encoder is our own (`qr` below: byte mode with UTF-8 text, versions 1–40, levels
//! L/M/Q/H, Reed–Solomon over GF(256), the eight masks scored with the standard penalty rules).
//! Nothing is sent anywhere: the code is drawn with egui's painter and saved or copied locally.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

use eframe::egui::{self, Color32, RichText, Stroke, Vec2};
use serde::{Deserialize, Serialize};

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use qr::{Ecl, EncodeError, QrCode};

// ---------------------------------------------------------------------------------------------
// The encoder
// ---------------------------------------------------------------------------------------------

pub mod qr {
    use serde::{Deserialize, Serialize};

    /// The error-correction level: how much of the code may be damaged and still read.
    #[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
    pub enum Ecl {
        L,
        #[default]
        M,
        Q,
        H,
    }

    impl Ecl {
        pub const ALL: [Ecl; 4] = [Ecl::L, Ecl::M, Ecl::Q, Ecl::H];

        fn ord(self) -> usize {
            self as usize
        }

        /// The two bits this level has in the format information.
        pub fn format_bits(self) -> u32 {
            match self {
                Ecl::L => 1,
                Ecl::M => 0,
                Ecl::Q => 3,
                Ecl::H => 2,
            }
        }

        pub fn letter(self) -> &'static str {
            ["L", "M", "Q", "H"][self.ord()]
        }

        /// About how many percent of the codewords can be restored.
        pub fn recovery(self) -> u8 {
            [7, 15, 25, 30][self.ord()]
        }
    }

    pub const MAX_VERSION: u8 = 40;

    /// Error-correction codewords per block, by level (L, M, Q, H) and version (index 0 unused).
    const ECC_PER_BLOCK: [[u8; 41]; 4] = [
        [0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
        [0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28],
        [0, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
        [0, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
    ];

    /// Number of error-correction blocks, by level and version (index 0 unused).
    const NUM_BLOCKS: [[u8; 41]; 4] = [
        [0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25],
        [0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49],
        [0, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68],
        [0, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81],
    ];

    /// Modules on a side: 21 for version 1, 177 for version 40.
    pub fn size_of(version: u8) -> usize {
        version as usize * 4 + 17
    }

    /// Modules left for data and error correction once the function patterns are drawn
    /// (remainder bits included).
    pub fn raw_data_modules(version: u8) -> usize {
        let v = version as usize;
        let mut r = (16 * v + 128) * v + 64;
        if v >= 2 {
            let n = v / 7 + 2;
            r -= (25 * n - 10) * n - 55;
            if v >= 7 {
                r -= 36;
            }
        }
        r
    }

    pub fn total_codewords(version: u8) -> usize {
        raw_data_modules(version) / 8
    }

    /// (number of blocks, error-correction codewords per block).
    pub fn blocks(version: u8, ecl: Ecl) -> (usize, usize) {
        (NUM_BLOCKS[ecl.ord()][version as usize] as usize, ECC_PER_BLOCK[ecl.ord()][version as usize] as usize)
    }

    pub fn data_codewords(version: u8, ecl: Ecl) -> usize {
        let (nb, ecc) = blocks(version, ecl);
        total_codewords(version) - nb * ecc
    }

    /// Bits of the byte-mode character count.
    fn count_bits(version: u8) -> usize {
        if version <= 9 {
            8
        } else {
            16
        }
    }

    /// The most bytes a code of this version and level holds in byte mode.
    pub fn byte_capacity(version: u8, ecl: Ecl) -> usize {
        (data_codewords(version, ecl) * 8 - 4 - count_bits(version)) / 8
    }

    /// The most bytes any QR code holds at this level (version 40).
    pub fn max_bytes(ecl: Ecl) -> usize {
        byte_capacity(MAX_VERSION, ecl)
    }

    /// Centres of the alignment patterns along each axis.
    pub fn alignment_positions(version: u8) -> Vec<usize> {
        let v = version as usize;
        if v == 1 {
            return Vec::new();
        }
        let n = v / 7 + 2;
        let step = if v == 32 { 26 } else { (v * 4 + n * 2 + 1) / (n * 2 - 2) * 2 };
        let mut res = vec![6];
        let mut pos = size_of(version) - 7;
        while res.len() < n {
            res.insert(1, pos);
            pos = pos.saturating_sub(step);
        }
        res
    }

    // --- GF(256) and Reed–Solomon ---------------------------------------------------------

    /// Multiplication in GF(2^8) modulo x^8 + x^4 + x^3 + x^2 + 1 (0x11D).
    pub fn gf_mul(x: u8, y: u8) -> u8 {
        let mut z: u16 = 0;
        for i in (0..8).rev() {
            z = (z << 1) ^ ((z >> 7) * 0x11D);
            z ^= ((y as u16 >> i) & 1) * x as u16;
        }
        z as u8
    }

    /// The generator polynomial of the given degree, roots α^0 … α^(degree-1), leading 1 left out.
    pub fn rs_divisor(degree: usize) -> Vec<u8> {
        let mut result = vec![0u8; degree];
        if degree == 0 {
            return result;
        }
        result[degree - 1] = 1;
        let mut root = 1u8;
        for _ in 0..degree {
            for j in 0..degree {
                result[j] = gf_mul(result[j], root);
                if j + 1 < degree {
                    result[j] ^= result[j + 1];
                }
            }
            root = gf_mul(root, 0x02);
        }
        result
    }

    /// The error-correction codewords of `data`: the remainder of data·x^n divided by the generator.
    pub fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
        let mut result = vec![0u8; divisor.len()];
        for &b in data {
            let factor = b ^ result.remove(0);
            result.push(0);
            for (r, &d) in result.iter_mut().zip(divisor) {
                *r ^= gf_mul(d, factor);
            }
        }
        result
    }

    // --- Format and version information ------------------------------------------------

    /// The 15 format bits (level, mask, BCH code, XOR 0x5412).
    pub fn format_bits(ecl: Ecl, mask: u8) -> u32 {
        let data = ecl.format_bits() << 3 | mask as u32;
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        ((data << 10) | rem) ^ 0x5412
    }

    /// The 18 version bits (version 7 and up).
    pub fn version_bits(version: u8) -> u32 {
        let mut rem = version as u32;
        for _ in 0..12 {
            rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
        }
        (version as u32) << 12 | rem
    }

    /// Whether mask `mask` flips the module at column x, row y.
    pub fn mask_bit(mask: u8, x: usize, y: usize) -> bool {
        match mask {
            0 => (x + y) % 2 == 0,
            1 => y % 2 == 0,
            2 => x % 3 == 0,
            3 => (x + y) % 3 == 0,
            4 => (x / 3 + y / 2) % 2 == 0,
            5 => x * y % 2 + x * y % 3 == 0,
            6 => (x * y % 2 + x * y % 3) % 2 == 0,
            _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
        }
    }

    // --- The code -----------------------------------------------------------------------

    /// A finished QR code: `size`×`size` modules, true = dark.
    #[derive(Clone, Debug)]
    pub struct QrCode {
        pub version: u8,
        pub ecl: Ecl,
        pub mask: u8,
        pub size: usize,
        /// Bytes of data in the code.
        pub data_len: usize,
        modules: Vec<bool>,
    }

    impl QrCode {
        pub fn get(&self, x: usize, y: usize) -> bool {
            self.modules[y * self.size + x]
        }

        /// The most bytes this version and level holds.
        pub fn capacity(&self) -> usize {
            byte_capacity(self.version, self.ecl)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum EncodeError {
        TooLong { len: usize, max: usize },
    }

    /// Encodes the bytes in byte mode at the smallest version that holds them, with the mask of
    /// the lowest penalty.
    pub fn encode(data: &[u8], ecl: Ecl) -> Result<QrCode, EncodeError> {
        encode_opts(data, ecl, None)
    }

    /// `encode` with a fixed mask (0–7) instead of the best one.
    pub fn encode_opts(data: &[u8], ecl: Ecl, mask: Option<u8>) -> Result<QrCode, EncodeError> {
        let version = (1..=MAX_VERSION).find(|&v| data.len() <= byte_capacity(v, ecl)).ok_or(EncodeError::TooLong { len: data.len(), max: max_bytes(ecl) })?;
        let cw = data_codewords_of(data, version, ecl);
        let all = add_ecc_and_interleave(&cw, version, ecl);
        let mut g = Grid::new(version);
        g.draw_function_patterns();
        g.draw_codewords(&all);
        let mask = match mask {
            Some(m) => m.min(7),
            None => (0..8u8)
                .min_by_key(|&m| {
                    let mut t = g.clone();
                    t.apply_mask(m);
                    t.draw_format(ecl, m);
                    t.penalty()
                })
                .unwrap_or(0),
        };
        g.apply_mask(mask);
        g.draw_format(ecl, mask);
        Ok(QrCode { version, ecl, mask, size: g.size, data_len: data.len(), modules: g.m })
    }

    /// The data codewords: mode 0100, count, bytes, terminator, padding to bytes, 0xEC/0x11 pads.
    pub fn data_codewords_of(data: &[u8], version: u8, ecl: Ecl) -> Vec<u8> {
        let cap = data_codewords(version, ecl) * 8;
        let mut bits: Vec<bool> = Vec::with_capacity(cap);
        let mut push = |bits: &mut Vec<bool>, v: u32, n: usize| {
            for i in (0..n).rev() {
                bits.push((v >> i) & 1 != 0);
            }
        };
        push(&mut bits, 0b0100, 4);
        push(&mut bits, data.len() as u32, count_bits(version));
        for &b in data {
            push(&mut bits, b as u32, 8);
        }
        let term = (cap - bits.len()).min(4);
        push(&mut bits, 0, term);
        let pad = (8 - bits.len() % 8) % 8;
        push(&mut bits, 0, pad);
        let mut out: Vec<u8> = bits.chunks(8).map(|c| c.iter().fold(0u8, |a, &b| a << 1 | b as u8)).collect();
        let mut pad_byte = 0xEC;
        while out.len() * 8 < cap {
            out.push(pad_byte);
            pad_byte ^= 0xEC ^ 0x11;
        }
        out
    }

    /// Splits the data into blocks, adds each block's error correction and interleaves them.
    pub fn add_ecc_and_interleave(data: &[u8], version: u8, ecl: Ecl) -> Vec<u8> {
        let (nb, ecc_len) = blocks(version, ecl);
        let raw = total_codewords(version);
        let short = nb - raw % nb;
        let short_len = raw / nb;
        let div = rs_divisor(ecc_len);
        let mut blocks: Vec<Vec<u8>> = Vec::with_capacity(nb);
        let mut k = 0;
        for i in 0..nb {
            let dl = short_len - ecc_len + usize::from(i >= short);
            let mut dat = data[k..k + dl].to_vec();
            k += dl;
            let ecc = rs_remainder(&dat, &div);
            if i < short {
                dat.push(0);
            }
            dat.extend(ecc);
            blocks.push(dat);
        }
        let mut out = Vec::with_capacity(raw);
        for i in 0..blocks[0].len() {
            for (j, b) in blocks.iter().enumerate() {
                if i != short_len - ecc_len || j >= short {
                    out.push(b[i]);
                }
            }
        }
        out
    }

    /// The module grid while a code is built; `f` marks the function modules.
    #[derive(Clone)]
    struct Grid {
        size: usize,
        version: u8,
        m: Vec<bool>,
        f: Vec<bool>,
    }

    impl Grid {
        fn new(version: u8) -> Self {
            let size = size_of(version);
            Grid { size, version, m: vec![false; size * size], f: vec![false; size * size] }
        }

        fn set_fn(&mut self, x: usize, y: usize, dark: bool) {
            let i = y * self.size + x;
            self.m[i] = dark;
            self.f[i] = true;
        }

        fn draw_function_patterns(&mut self) {
            let n = self.size;
            for i in 0..n {
                self.set_fn(6, i, i % 2 == 0);
                self.set_fn(i, 6, i % 2 == 0);
            }
            self.draw_finder(3, 3);
            self.draw_finder(n as isize - 4, 3);
            self.draw_finder(3, n as isize - 4);
            let pos = alignment_positions(self.version);
            let k = pos.len();
            for i in 0..k {
                for j in 0..k {
                    if (i == 0 && j == 0) || (i == 0 && j == k - 1) || (i == k - 1 && j == 0) {
                        continue;
                    }
                    self.draw_alignment(pos[i], pos[j]);
                }
            }
            // Placeholder format bits mark their modules as function modules.
            self.draw_format(Ecl::L, 0);
            self.draw_version();
        }

        /// The 7×7 finder with its light separator (clipped at the edges).
        fn draw_finder(&mut self, cx: isize, cy: isize) {
            for dy in -4isize..=4 {
                for dx in -4isize..=4 {
                    let (x, y) = (cx + dx, cy + dy);
                    if x >= 0 && y >= 0 && (x as usize) < self.size && (y as usize) < self.size {
                        let d = dx.abs().max(dy.abs());
                        self.set_fn(x as usize, y as usize, d != 2 && d != 4);
                    }
                }
            }
        }

        fn draw_alignment(&mut self, cx: usize, cy: usize) {
            for dy in -2isize..=2 {
                for dx in -2isize..=2 {
                    let d = dx.abs().max(dy.abs());
                    self.set_fn((cx as isize + dx) as usize, (cy as isize + dy) as usize, d != 1);
                }
            }
        }

        fn draw_format(&mut self, ecl: Ecl, mask: u8) {
            let bits = format_bits(ecl, mask);
            let bit = |i: usize| (bits >> i) & 1 != 0;
            let n = self.size;
            for i in 0..6 {
                self.set_fn(8, i, bit(i));
            }
            self.set_fn(8, 7, bit(6));
            self.set_fn(8, 8, bit(7));
            self.set_fn(7, 8, bit(8));
            for i in 9..15 {
                self.set_fn(14 - i, 8, bit(i));
            }
            for i in 0..8 {
                self.set_fn(n - 1 - i, 8, bit(i));
            }
            for i in 8..15 {
                self.set_fn(8, n - 15 + i, bit(i));
            }
            // The dark module, always dark.
            self.set_fn(8, n - 8, true);
        }

        fn draw_version(&mut self) {
            if self.version < 7 {
                return;
            }
            let bits = version_bits(self.version);
            for i in 0..18 {
                let b = (bits >> i) & 1 != 0;
                let a = self.size - 11 + i % 3;
                let c = i / 3;
                self.set_fn(a, c, b);
                self.set_fn(c, a, b);
            }
        }

        /// The data modules in the standard order: two-column strips from the right, zig-zagging
        /// up and down, skipping the vertical timing column.
        fn data_positions(&self) -> Vec<usize> {
            let n = self.size;
            let mut out = Vec::new();
            let mut right = n as isize - 1;
            while right >= 1 {
                if right == 6 {
                    right = 5;
                }
                let upward = ((right + 1) & 2) == 0;
                for vert in 0..n {
                    for j in 0..2 {
                        let x = (right - j) as usize;
                        let y = if upward { n - 1 - vert } else { vert };
                        let idx = y * n + x;
                        if !self.f[idx] {
                            out.push(idx);
                        }
                    }
                }
                right -= 2;
            }
            out
        }

        fn draw_codewords(&mut self, data: &[u8]) {
            let total = data.len() * 8;
            for (i, idx) in self.data_positions().into_iter().enumerate() {
                // Remainder bits stay light (before masking).
                self.m[idx] = i < total && (data[i >> 3] >> (7 - (i & 7))) & 1 != 0;
            }
        }

        fn apply_mask(&mut self, mask: u8) {
            let n = self.size;
            for y in 0..n {
                for x in 0..n {
                    let i = y * n + x;
                    if !self.f[i] && mask_bit(mask, x, y) {
                        self.m[i] ^= true;
                    }
                }
            }
        }

        fn penalty(&self) -> u32 {
            penalty(&self.m, self.size)
        }
    }

    /// The standard mask penalty: runs of five or more (N1 = 3), 2×2 blocks (N2 = 3),
    /// finder-like 1:1:3:1:1 patterns with four light modules on a side, inside the code (N3 = 40),
    /// and the distance of the dark share from 50 % (N4 = 10 per 5 %).
    pub fn penalty(m: &[bool], n: usize) -> u32 {
        let at = |x: usize, y: usize| m[y * n + x];
        let mut s = 0;
        let mut line = Vec::with_capacity(n);
        for horizontal in [true, false] {
            for a in 0..n {
                line.clear();
                line.extend((0..n).map(|b| if horizontal { at(b, a) } else { at(a, b) }));
                s += line_penalty(&line);
            }
        }
        for y in 0..n.saturating_sub(1) {
            for x in 0..n - 1 {
                let c = at(x, y);
                if c == at(x + 1, y) && c == at(x, y + 1) && c == at(x + 1, y + 1) {
                    s += 3;
                }
            }
        }
        let dark = m.iter().filter(|&&b| b).count();
        let total = (n * n).max(1);
        // |ceil(dark % / 5) - 10|, as the common encoders count it.
        let k = (((dark * 20 + total - 1) / total) as i64 - 10).unsigned_abs() as u32;
        s + k * 10
    }

    fn line_penalty(line: &[bool]) -> u32 {
        let mut s = 0;
        let mut run = 1;
        for i in 1..=line.len() {
            if i < line.len() && line[i] == line[i - 1] {
                run += 1;
            } else {
                if run >= 5 {
                    s += 3 + (run - 5);
                }
                run = 1;
            }
        }
        const A: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];
        const B: [bool; 11] = [false, false, false, false, true, false, true, true, true, false, true];
        for w in line.windows(11) {
            if w == A || w == B {
                s += 40;
            }
        }
        s
    }

    /// Reads a code back (tests only): checks the format and version information, every function
    /// module and each block's error correction, then returns the byte-mode data.
    #[cfg(test)]
    pub fn decode(code: &QrCode) -> Result<Vec<u8>, String> {
        let n = code.size;
        if n < 21 || (n - 17) % 4 != 0 {
            return Err("bad size".into());
        }
        let version = ((n - 17) / 4) as u8;
        let g = |x: usize, y: usize| code.get(x, y) as u32;
        let mut f1 = 0u32;
        for i in 0..6 {
            f1 |= g(8, i) << i;
        }
        f1 |= g(8, 7) << 6 | g(8, 8) << 7 | g(7, 8) << 8;
        for i in 9..15 {
            f1 |= g(14 - i, 8) << i;
        }
        let mut f2 = 0u32;
        for i in 0..8 {
            f2 |= g(n - 1 - i, 8) << i;
        }
        for i in 8..15 {
            f2 |= g(8, n - 15 + i) << i;
        }
        if f1 != f2 {
            return Err("format copies differ".into());
        }
        let (ecl, mask) = Ecl::ALL.iter().flat_map(|&e| (0..8u8).map(move |m| (e, m))).find(|&(e, m)| format_bits(e, m) == f1).ok_or("format bits do not decode")?;
        if version >= 7 {
            let (mut v1, mut v2) = (0u32, 0u32);
            for i in 0..18 {
                v1 |= g(n - 11 + i % 3, i / 3) << i;
                v2 |= g(i / 3, n - 11 + i % 3) << i;
            }
            if v1 != v2 || v1 != version_bits(version) {
                return Err("version bits".into());
            }
        }
        let mut grid = Grid::new(version);
        grid.draw_function_patterns();
        grid.draw_format(ecl, mask);
        for y in 0..n {
            for x in 0..n {
                let i = y * n + x;
                if grid.f[i] && grid.m[i] != code.get(x, y) {
                    return Err(format!("function module ({x},{y})"));
                }
            }
        }
        let pos = grid.data_positions();
        let raw_len = total_codewords(version);
        let mut raw = vec![0u8; raw_len];
        for (i, &idx) in pos.iter().enumerate().take(raw_len * 8) {
            let (x, y) = (idx % n, idx / n);
            if code.get(x, y) ^ mask_bit(mask, x, y) {
                raw[i >> 3] |= 1 << (7 - (i & 7));
            }
        }
        let (nb, ecc_len) = blocks(version, ecl);
        let short = nb - raw_len % nb;
        let short_len = raw_len / nb;
        let mut bl: Vec<Vec<u8>> = vec![Vec::new(); nb];
        let mut it = raw.iter();
        for i in 0..=short_len {
            for (j, b) in bl.iter_mut().enumerate() {
                if i != short_len - ecc_len || j >= short {
                    if let Some(&c) = it.next() {
                        b.push(c);
                    }
                }
            }
        }
        let div = rs_divisor(ecc_len);
        let mut data = Vec::new();
        for b in &bl {
            let (d, e) = b.split_at(b.len() - ecc_len);
            if rs_remainder(d, &div) != e {
                return Err("error correction does not match".into());
            }
            data.extend_from_slice(d);
        }
        let bit = |i: usize| (data[i >> 3] >> (7 - (i & 7))) as u32 & 1;
        let read = |at: usize, k: usize| (0..k).fold(0u32, |a, i| a << 1 | bit(at + i));
        if read(0, 4) != 0b0100 {
            return Err("not byte mode".into());
        }
        let cb = count_bits(version);
        let len = read(4, cb) as usize;
        if 4 + cb + len * 8 > data.len() * 8 {
            return Err("count too long".into());
        }
        Ok((0..len).map(|k| read(4 + cb + k * 8, 8) as u8).collect())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn eval(cw: &[u8], x: u8) -> u8 {
            cw.iter().fold(0u8, |acc, &c| gf_mul(acc, x) ^ c)
        }

        #[test]
        fn gf_mul_basics() {
            assert_eq!(gf_mul(0, 0x53), 0);
            assert_eq!(gf_mul(1, 0x53), 0x53);
            assert_eq!(gf_mul(2, 0x80), 0x1D);
            // α^255 = 1.
            let mut a = 1u8;
            for _ in 0..255 {
                a = gf_mul(a, 2);
            }
            assert_eq!(a, 1);
        }

        #[test]
        fn reed_solomon_known_vector() {
            // "HELLO WORLD", 1-M (the worked example of the QR standard tutorials).
            let data = [32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17];
            let ecc = rs_remainder(&data, &rs_divisor(10));
            assert_eq!(ecc, vec![196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
        }

        #[test]
        fn reed_solomon_codewords_have_zero_syndromes() {
            for (deg, data) in [(7usize, b"abcdefghijklmnopqrs".to_vec()), (30, (0..=118u8).collect()), (18, vec![0xFF; 15])] {
                let ecc = rs_remainder(&data, &rs_divisor(deg));
                let mut cw = data.clone();
                cw.extend(&ecc);
                let mut x = 1u8;
                for _ in 0..deg {
                    assert_eq!(eval(&cw, x), 0);
                    x = gf_mul(x, 2);
                }
                // A changed codeword breaks the syndromes.
                cw[3] ^= 0x10;
                assert_ne!(eval(&cw, 1), 0);
            }
        }

        #[test]
        fn format_bits_match_the_standard_table() {
            assert_eq!(format_bits(Ecl::L, 0), 0b111011111000100);
            assert_eq!(format_bits(Ecl::L, 1), 0b111001011110011);
            assert_eq!(format_bits(Ecl::L, 4), 0b110011000101111);
            assert_eq!(format_bits(Ecl::M, 0), 0b101010000010010);
            assert_eq!(format_bits(Ecl::Q, 0), 0b011010101011111);
            assert_eq!(format_bits(Ecl::H, 0), 0b001011010001001);
            // All 32 differ.
            let mut all: Vec<u32> = Ecl::ALL.iter().flat_map(|&e| (0..8).map(move |m| format_bits(e, m))).collect();
            all.sort();
            all.dedup();
            assert_eq!(all.len(), 32);
        }

        #[test]
        fn version_bits_match_the_standard_table() {
            assert_eq!(version_bits(7), 0x07C94);
            assert_eq!(version_bits(8), 0x085BC);
            assert_eq!(version_bits(21), 0x15683);
            assert_eq!(version_bits(40), 0x28C69);
        }

        #[test]
        fn capacities_match_the_standard() {
            assert_eq!(total_codewords(1), 26);
            assert_eq!(total_codewords(40), 3706);
            assert_eq!([Ecl::L, Ecl::M, Ecl::Q, Ecl::H].map(|e| byte_capacity(1, e)), [17, 14, 11, 7]);
            assert_eq!(byte_capacity(10, Ecl::L), 271);
            assert_eq!([Ecl::L, Ecl::M, Ecl::Q, Ecl::H].map(max_bytes), [2953, 2331, 1663, 1273]);
            for v in 1..=40u8 {
                for e in Ecl::ALL {
                    let (nb, ecc) = blocks(v, e);
                    assert!(nb >= 1 && ecc >= 7, "v{v} {e:?}");
                    assert!(total_codewords(v) / nb > ecc);
                    assert!(byte_capacity(v, e) > if v > 1 { byte_capacity(v - 1, e) } else { 0 });
                }
            }
        }

        #[test]
        fn alignment_positions_match_the_standard() {
            assert!(alignment_positions(1).is_empty());
            assert_eq!(alignment_positions(2), vec![6, 18]);
            assert_eq!(alignment_positions(7), vec![6, 22, 38]);
            assert_eq!(alignment_positions(32), vec![6, 34, 60, 86, 112, 138]);
            assert_eq!(alignment_positions(40), vec![6, 30, 58, 86, 114, 142, 170]);
        }

        #[test]
        fn data_positions_cover_the_raw_modules() {
            for v in [1u8, 2, 6, 7, 14, 40] {
                let mut g = Grid::new(v);
                g.draw_function_patterns();
                assert_eq!(g.data_positions().len(), raw_data_modules(v), "v{v}");
            }
        }

        #[test]
        fn data_codewords_are_padded() {
            let cw = data_codewords_of(b"HI", 1, Ecl::M);
            assert_eq!(cw.len(), 16);
            // 0100 00000010 01001000 01001001 0000 → 0x40 0x24 0x84 0x90, then EC 11 EC …
            assert_eq!(&cw[..6], &[0x40, 0x24, 0x84, 0x90, 0xEC, 0x11]);
        }

        fn finder_ok(c: &QrCode, x0: usize, y0: usize) -> bool {
            (0..7isize).all(|dy| (0..7isize).all(|dx| c.get(x0 + dx as usize, y0 + dy as usize) == ((dx - 3).abs().max((dy - 3).abs()) != 2)))
        }

        #[test]
        fn hello_world_encodes_and_reads_back() {
            let c = encode(b"HELLO WORLD", Ecl::M).unwrap();
            assert_eq!((c.version, c.size), (1, 21));
            assert!(finder_ok(&c, 0, 0) && finder_ok(&c, 14, 0) && finder_ok(&c, 0, 14));
            // Separators are light, timing patterns alternate.
            for i in 0..8 {
                assert!(!c.get(7, i) && !c.get(i, 7) && !c.get(13, i) && !c.get(i, 13));
            }
            for i in 8..13 {
                assert_eq!(c.get(i, 6), i % 2 == 0);
                assert_eq!(c.get(6, i), i % 2 == 0);
            }
            assert!(c.get(8, 13), "dark module");
            assert_eq!(decode(&c).unwrap(), b"HELLO WORLD");
        }

        fn rows(c: &QrCode) -> Vec<String> {
            (0..c.size).map(|y| (0..c.size).map(|x| if c.get(x, y) { '#' } else { '.' }).collect()).collect()
        }

        /// Matrices made by an independent encoder (the `qrcode` npm package, byte mode, its own
        /// mask choice): ours match module for module, mask included.
        #[test]
        fn known_matrices_match_module_for_module() {
            let hello = [
                "#######.##..#.#######",
                "#.....#....#..#.....#",
                "#.###.#..#.#..#.###.#",
                "#.###.#.#..#..#.###.#",
                "#.###.#.###.#.#.###.#",
                "#.....#.#..#..#.....#",
                "#######.#.#.#.#######",
                "........#..##........",
                "#...#.######.#####..#",
                "...#....#.###....####",
                "..######..##.##.#..#.",
                "#####...##...#.......",
                "#####.#.#.#.#.##..##.",
                "........#.#.####.#.##",
                "#######.###.#.#.##.#.",
                "#.....#..#.###.##..##",
                "#.###.#.##.#.##...##.",
                "#.###.#..#..#...##.##",
                "#.###.#..###...###...",
                "#.....#....#.#.......",
                "#######.#########.#.#",
            ];
            let c = encode(b"HELLO WORLD", Ecl::M).unwrap();
            assert_eq!((c.version, c.mask), (1, 4));
            assert_eq!(rows(&c), hello);
            let url = [
                "#######....##.#...#######",
                "#.....#..##..##.#.#.....#",
                "#.###.#.....#.#...#.###.#",
                "#.###.#.#...##..#.#.###.#",
                "#.###.#.##...#..#.#.###.#",
                "#.....#....##.#...#.....#",
                "#######.#.#.#.#.#.#######",
                "..........##..###........",
                "##...###.#.#........##...",
                "#...#..###..######.#####.",
                "#.##..#.#.#..####..#.#.##",
                ".##..#...#..##..#.##.#..#",
                "###..#####.###.##.##....#",
                "##.....##......##..#...#.",
                "#..#####..###..#..####.##",
                "#.###..#...#.....###.##.#",
                "#...#####.##....#####.#..",
                "........#...###.#...#....",
                "#######.#..#....#.#.#...#",
                "#.....#.###.##.##...#..#.",
                "#.###.#..##.#.#######.#.#",
                "#.###.#...#...#.###....##",
                "#.###.#..#.##..#.....##.#",
                "#.....#.##.#..####.##...#",
                "#######.#.#..##.#.#..#..#",
            ];
            let c = encode(b"https://example.com", Ecl::L).unwrap();
            assert_eq!((c.version, c.mask), (2, 5));
            assert_eq!(rows(&c), url);
        }

        #[test]
        fn url_and_unicode_round_trip_at_every_level() {
            for e in Ecl::ALL {
                let c = encode(b"https://example.com", e).unwrap();
                assert_eq!(c.version, if e == Ecl::L { 2 } else if e == Ecl::H { 3 } else { 2 });
                assert_eq!(decode(&c).unwrap(), b"https://example.com");
                let vi = "Xin chào thế giới — Tiếng Việt có dấu".as_bytes();
                assert_eq!(decode(&encode(vi, e).unwrap()).unwrap(), vi);
            }
        }

        #[test]
        fn every_mask_reads_back() {
            for m in 0..8 {
                let c = encode_opts(b"mask test 123", Ecl::Q, Some(m)).unwrap();
                assert_eq!(c.mask, m);
                assert_eq!(decode(&c).unwrap(), b"mask test 123");
            }
        }

        #[test]
        fn chosen_mask_has_the_lowest_penalty() {
            let best = encode(b"https://example.com/a/b?c=d", Ecl::M).unwrap();
            let score = |c: &QrCode| penalty(&c.modules, c.size);
            for m in 0..8 {
                assert!(score(&best) <= score(&encode_opts(b"https://example.com/a/b?c=d", Ecl::M, Some(m)).unwrap()));
            }
        }

        #[test]
        fn large_versions_with_many_blocks_read_back() {
            for (len, e) in [(100usize, Ecl::H), (500, Ecl::Q), (1500, Ecl::M), (2953, Ecl::L), (1273, Ecl::H)] {
                let data: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
                let c = encode(&data, e).unwrap();
                assert_eq!(decode(&c).unwrap(), data, "{len} {e:?} v{}", c.version);
            }
            assert_eq!(encode(&vec![b'a'; 2953], Ecl::L).unwrap().version, 40);
        }

        #[test]
        fn too_long_is_an_error() {
            assert_eq!(encode(&vec![0u8; 2954], Ecl::L).unwrap_err(), EncodeError::TooLong { len: 2954, max: 2953 });
            assert_eq!(encode(&vec![0u8; 1274], Ecl::H).unwrap_err(), EncodeError::TooLong { len: 1274, max: 1273 });
        }

        #[test]
        fn empty_data_still_encodes() {
            let c = encode(b"", Ecl::H).unwrap();
            assert_eq!(c.version, 1);
            assert_eq!(decode(&c).unwrap(), b"");
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Payloads of the presets
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Serialize, Deserialize)]
enum Preset {
    #[default]
    Text,
    Wifi,
    Contact,
    Email,
    Phone,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum WifiSec {
    #[default]
    Wpa,
    Wep,
    Open,
}

#[derive(Default)]
struct Wifi {
    ssid: String,
    password: String,
    sec: WifiSec,
    hidden: bool,
    show: bool,
}

#[derive(Default)]
struct Contact {
    family: String,
    given: String,
    org: String,
    title: String,
    phone: String,
    email: String,
    url: String,
    address: String,
    note: String,
}

#[derive(Default)]
struct Email {
    to: String,
    subject: String,
    body: String,
}

#[derive(Default)]
struct Phone {
    number: String,
    message: String,
}

/// Backslash-escapes the characters the WIFI: format reserves.
fn wifi_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// `WIFI:T:WPA;S:<ssid>;P:<password>;H:true;;` (the format phones read to join a network).
fn wifi_payload(w: &Wifi) -> String {
    if w.ssid.is_empty() {
        return String::new();
    }
    let mut s = String::from("WIFI:");
    match w.sec {
        WifiSec::Wpa => s.push_str("T:WPA;"),
        WifiSec::Wep => s.push_str("T:WEP;"),
        WifiSec::Open => s.push_str("T:nopass;"),
    }
    s.push_str(&format!("S:{};", wifi_escape(&w.ssid)));
    if w.sec != WifiSec::Open && !w.password.is_empty() {
        s.push_str(&format!("P:{};", wifi_escape(&w.password)));
    }
    if w.hidden {
        s.push_str("H:true;");
    }
    s.push(';');
    s
}

/// vCard 3.0 text escaping.
fn vcard_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.trim().chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            ',' => o.push_str("\\,"),
            ';' => o.push_str("\\;"),
            '\n' => o.push_str("\\n"),
            '\r' => {}
            c => o.push(c),
        }
    }
    o
}

/// A vCard 3.0 contact card, empty when every field is.
fn vcard_payload(c: &Contact) -> String {
    let fields = [&c.family, &c.given, &c.org, &c.title, &c.phone, &c.email, &c.url, &c.address, &c.note];
    if fields.iter().all(|f| f.trim().is_empty()) {
        return String::new();
    }
    let mut v = String::from("BEGIN:VCARD\r\nVERSION:3.0\r\n");
    let (fam, giv) = (vcard_escape(&c.family), vcard_escape(&c.given));
    v.push_str(&format!("N:{fam};{giv};;;\r\n"));
    // Vietnamese order: family name first.
    let full = [fam.as_str(), giv.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
    let full = if full.is_empty() { vcard_escape(&c.org) } else { full };
    v.push_str(&format!("FN:{full}\r\n"));
    for (key, val) in [("ORG", &c.org), ("TITLE", &c.title), ("TEL;TYPE=CELL", &c.phone), ("EMAIL", &c.email), ("URL", &c.url)] {
        if !val.trim().is_empty() {
            v.push_str(&format!("{key}:{}\r\n", vcard_escape(val)));
        }
    }
    if !c.address.trim().is_empty() {
        v.push_str(&format!("ADR:;;{};;;;\r\n", vcard_escape(&c.address)));
    }
    if !c.note.trim().is_empty() {
        v.push_str(&format!("NOTE:{}\r\n", vcard_escape(&c.note)));
    }
    v.push_str("END:VCARD");
    v
}

/// Percent-encodes everything but RFC 3986's unreserved characters and `keep`.
fn pct(s: &str, keep: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || keep.as_bytes().contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `mailto:to?subject=…&body=…`.
fn email_payload(e: &Email) -> String {
    if e.to.trim().is_empty() && e.subject.trim().is_empty() && e.body.trim().is_empty() {
        return String::new();
    }
    let mut s = format!("mailto:{}", pct(e.to.trim(), "@,+"));
    let mut q = Vec::new();
    if !e.subject.is_empty() {
        q.push(format!("subject={}", pct(&e.subject, "")));
    }
    if !e.body.is_empty() {
        q.push(format!("body={}", pct(&e.body.replace("\r\n", "\n").replace('\n', "\r\n"), "")));
    }
    if !q.is_empty() {
        s.push('?');
        s.push_str(&q.join("&"));
    }
    s
}

/// Keeps the characters a dialler understands.
fn clean_number(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_digit() || matches!(c, '+' | '*' | '#')).collect()
}

/// `tel:<number>`, or `SMSTO:<number>:<message>` with a message.
fn phone_payload(p: &Phone) -> String {
    let n = clean_number(&p.number);
    if n.is_empty() {
        return String::new();
    }
    if p.message.trim().is_empty() {
        format!("tel:{n}")
    } else {
        format!("SMSTO:{n}:{}", p.message)
    }
}

// ---------------------------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------------------------

/// The largest exported image side, in pixels.
const MAX_EXPORT_PX: usize = 8192;
/// The largest image put on the clipboard.
const MAX_CLIP_PX: usize = 4096;

/// The pixels per module actually used so the image stays under `max` pixels a side.
fn export_scale(code_size: usize, margin: usize, module_px: usize, max: usize) -> usize {
    let total = code_size + 2 * margin;
    module_px.min(max / total.max(1)).max(1)
}

/// The code as RGB pixels: (side in pixels, bytes).
fn render_rgb(code: &QrCode, margin: usize, scale: usize, fg: [u8; 3], bg: [u8; 3]) -> (usize, Vec<u8>) {
    let side = (code.size + 2 * margin) * scale;
    let mut px = Vec::with_capacity(side * side * 3);
    let mut row = Vec::with_capacity(side * 3);
    for my in 0..code.size + 2 * margin {
        row.clear();
        for mx in 0..code.size + 2 * margin {
            let dark = mx >= margin && my >= margin && mx < margin + code.size && my < margin + code.size && code.get(mx - margin, my - margin);
            let c = if dark { fg } else { bg };
            for _ in 0..scale {
                row.extend_from_slice(&c);
            }
        }
        for _ in 0..scale {
            px.extend_from_slice(&row);
        }
    }
    (side, px)
}

/// The code as an SVG: one path of horizontal runs on a background rectangle.
fn render_svg(code: &QrCode, margin: usize, module_px: usize, fg: [u8; 3], bg: [u8; 3]) -> String {
    let total = code.size + 2 * margin;
    let mut d = String::new();
    for y in 0..code.size {
        let mut x = 0;
        while x < code.size {
            if code.get(x, y) {
                let start = x;
                while x < code.size && code.get(x, y) {
                    x += 1;
                }
                d.push_str(&format!("M{} {}h{}v1h-{}z", start + margin, y + margin, x - start, x - start));
            } else {
                x += 1;
            }
        }
    }
    let hex = |c: [u8; 3]| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]);
    let px = total * module_px.max(1);
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" width=\"{px}\" height=\"{px}\" shape-rendering=\"crispEdges\">\n<rect width=\"{total}\" height=\"{total}\" fill=\"{}\"/>\n<path fill=\"{}\" d=\"{d}\"/>\n</svg>\n",
        hex(bg),
        hex(fg)
    )
}

fn luminance(c: [u8; 3]) -> f32 {
    let ch = |v: u8| {
        let v = v as f32 / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * ch(c[0]) + 0.7152 * ch(c[1]) + 0.0722 * ch(c[2])
}

/// The WCAG contrast ratio of two colours.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

/// What the page keeps between runs (native-tb-qr.json): the look, never the content (a Wi-Fi
/// password or a contact stays in memory only).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    preset: Preset,
    ecl: Ecl,
    module_px: u32,
    margin: u32,
    fg: [u8; 3],
    bg: [u8; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Settings { preset: Preset::Text, ecl: Ecl::M, module_px: 10, margin: 4, fg: [0, 0, 0], bg: [255, 255, 255] }
    }
}

impl Settings {
    fn sane(mut self) -> Self {
        self.module_px = self.module_px.clamp(1, 40);
        self.margin = self.margin.min(16);
        self
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-qr.json")
}

fn shot() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

fn load_settings() -> Settings {
    if shot() {
        return Settings::default();
    }
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Settings>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default().sane()
}

fn save_settings(s: &Settings) {
    // A screenshot run never writes the user's settings.
    if shot() {
        return;
    }
    if let Ok(json) = serde_json::to_string_pretty(s) {
        let path = saved_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, json);
    }
}

// ---------------------------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------------------------

type Encoded = Result<Arc<QrCode>, EncodeError>;

pub struct State {
    loaded: bool,
    s: Settings,
    saved: Settings,
    text: String,
    wifi: Wifi,
    contact: Contact,
    email: Email,
    phone: Phone,
    /// The last encode: its payload, level and result.
    cache: Option<(String, Ecl, Encoded)>,
    /// A PNG being written on a worker thread.
    saving: Option<Receiver<Result<PathBuf, String>>>,
}

impl Default for State {
    fn default() -> Self {
        State {
            loaded: false,
            s: Settings::default(),
            saved: Settings::default(),
            text: String::new(),
            wifi: Wifi::default(),
            contact: Contact::default(),
            email: Email::default(),
            phone: Phone::default(),
            cache: None,
            saving: None,
        }
    }
}

/// Room for the form at the left when the page is wide enough for two columns.
const TWO_COLUMNS_MIN: f32 = 700.0;

impl State {
    fn payload(&self) -> String {
        match self.s.preset {
            Preset::Text => {
                if self.text.trim().is_empty() {
                    String::new()
                } else {
                    self.text.clone()
                }
            }
            Preset::Wifi => wifi_payload(&self.wifi),
            Preset::Contact => vcard_payload(&self.contact),
            Preset::Email => email_payload(&self.email),
            Preset::Phone => phone_payload(&self.phone),
        }
    }

    /// The code of the current payload, encoded again only when the payload or level changed.
    fn current(&mut self) -> (String, Option<Encoded>) {
        let payload = self.payload();
        if payload.is_empty() {
            return (payload, None);
        }
        let stale = !matches!(&self.cache, Some((p, e, _)) if *p == payload && *e == self.s.ecl);
        if stale {
            let r = qr::encode(payload.as_bytes(), self.s.ecl).map(Arc::new);
            self.cache = Some((payload.clone(), self.s.ecl, r));
        }
        let r = self.cache.as_ref().map(|c| c.2.clone());
        (payload, r)
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if !self.loaded {
            self.loaded = true;
            self.s = load_settings();
            self.saved = self.s.clone();
        }
        self.poll_saving(ui.ctx());
        let (payload, enc) = self.current();
        let code = enc.as_ref().and_then(|r| r.as_ref().ok().cloned());

        self.toolbar(ui, p, &payload, code.as_deref());

        let avail = ui.available_rect_before_wrap();
        if avail.width() >= TWO_COLUMNS_MIN {
            let left_w = (avail.width() * 0.44).clamp(320.0, 480.0);
            let left = egui::Rect::from_min_size(avail.min, Vec2::new(left_w, avail.height()));
            let right = egui::Rect::from_min_max(egui::pos2(left.right() + 1.0, avail.top()), avail.max);
            ui.painter().vline(left.right() + 0.5, avail.y_range(), Stroke::new(1.0, p.border));
            ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                egui::ScrollArea::vertical().id_salt("tb-qr-form").auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| self.form(ui, p, &payload));
                });
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
                egui::Frame::new().fill(p.bg2).inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                    ui.set_min_size(ui.available_size());
                    self.preview(ui, p, enc.as_ref(), ui.available_height());
                });
            });
            ui.allocate_rect(avail, egui::Sense::hover());
        } else {
            egui::ScrollArea::vertical().id_salt("tb-qr-narrow").auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                    let h = ui.available_width().clamp(220.0, 380.0) + 90.0;
                    egui::Frame::new().fill(p.bg2).corner_radius(10).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.preview(ui, p, enc.as_ref(), h);
                    });
                    ui.add_space(12.0);
                    self.form(ui, p, &payload);
                });
            });
        }

        if self.s != self.saved {
            self.saved = self.s.clone();
            save_settings(&self.s);
        }
    }

    fn poll_saving(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.saving else { return };
        match rx.try_recv() {
            Ok(Ok(path)) => {
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display())));
                self.saving = None;
            }
            Ok(Err(e)) => {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được ảnh: {e}")));
                self.saving = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.saving = None,
        }
    }

    /// The preset switch, and the copy and save buttons on the right.
    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, payload: &str, code: Option<&QrCode>) {
        kit::toolbar_frame(p).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                let items = [
                    (Preset::Text, t("Văn bản / URL")),
                    (Preset::Wifi, t("Wi-Fi")),
                    (Preset::Contact, t("Danh bạ")),
                    (Preset::Email, t("Email")),
                    (Preset::Phone, t("Điện thoại / SMS")),
                ];
                kit::seg(ui, p, &mut self.s.preset, &items);
                ui.add_space(4.0);
                let enabled = code.is_some();
                ui.add_enabled_ui(enabled, |ui| {
                    if kit::btn(ui, p, "image", t("Sao chép ảnh")).on_hover_text(t("Sao chép mã QR vào bộ nhớ tạm dưới dạng ảnh")).clicked() {
                        if let Some(c) = code {
                            self.copy_image(ui.ctx(), c);
                        }
                    }
                    if kit::btn(ui, p, "save", t("Lưu PNG")).clicked() {
                        if let Some(c) = code {
                            self.save_png(ui.ctx(), c);
                        }
                    }
                    if kit::btn(ui, p, "file", t("Lưu SVG")).clicked() {
                        if let Some(c) = code {
                            self.save_svg(ui.ctx(), c);
                        }
                    }
                });
                ui.add_enabled_ui(!payload.is_empty(), |ui| {
                    if kit::btn(ui, p, "copy", t("Sao chép nội dung")).on_hover_text(t("Sao chép chuỗi được mã hoá trong mã QR")).clicked() {
                        ui.ctx().copy_text(payload.to_string());
                        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép nội dung"));
                    }
                });
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.min_rect().bottom() - 0.5, Stroke::new(1.0, p.border));
    }

    fn copy_image(&self, ctx: &egui::Context, code: &QrCode) {
        let margin = self.s.margin as usize;
        let scale = export_scale(code.size, margin, self.s.module_px as usize, MAX_CLIP_PX);
        let (side, rgb) = render_rgb(code, margin, scale, self.s.fg, self.s.bg);
        let rgba: Vec<u8> = rgb.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect();
        ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied([side, side], &rgba));
        kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép ảnh {side}×{side} px")));
    }

    fn save_png(&mut self, ctx: &egui::Context, code: &QrCode) {
        if self.saving.is_some() {
            return;
        }
        let Some(path) = rfd::FileDialog::new().set_title(t("Lưu mã QR")).add_filter("PNG", &["png"]).set_file_name("qr.png").save_file() else { return };
        let path = if path.extension().is_none() { path.with_extension("png") } else { path };
        let code = code.clone();
        let (margin, px, fg, bg) = (self.s.margin as usize, self.s.module_px as usize, self.s.fg, self.s.bg);
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let scale = export_scale(code.size, margin, px, MAX_EXPORT_PX);
            let (side, rgb) = render_rgb(&code, margin, scale, fg, bg);
            let r = image::RgbImage::from_raw(side as u32, side as u32, rgb)
                .ok_or_else(|| "buffer".to_string())
                .and_then(|img| img.save_with_format(&path, image::ImageFormat::Png).map_err(|e| e.to_string()))
                .map(|_| path);
            let _ = tx.send(r);
            ctx2.request_repaint();
        });
        self.saving = Some(rx);
    }

    fn save_svg(&self, ctx: &egui::Context, code: &QrCode) {
        let Some(path) = rfd::FileDialog::new().set_title(t("Lưu mã QR")).add_filter("SVG", &["svg"]).set_file_name("qr.svg").save_file() else { return };
        let path = if path.extension().is_none() { path.with_extension("svg") } else { path };
        let svg = render_svg(code, self.s.margin as usize, self.s.module_px as usize, self.s.fg, self.s.bg);
        match std::fs::write(&path, svg) {
            Ok(()) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display()))),
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được ảnh: {e}"))),
        }
    }

    // --- The form -----------------------------------------------------------------------

    fn form(&mut self, ui: &mut egui::Ui, p: &Palette, payload: &str) {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.spacing_mut().interact_size.y = 30.0;
        match self.s.preset {
            Preset::Text => {
                heading(ui, p, t("Nội dung"));
                let max = qr::max_bytes(self.s.ecl);
                ui.add(
                    egui::TextEdit::multiline(&mut self.text)
                        .hint_text(t("Nhập văn bản hoặc đường dẫn, ví dụ https://example.com"))
                        .desired_rows(6)
                        .desired_width(f32::INFINITY)
                        .margin(egui::Margin::symmetric(8, 6)),
                );
                let n = self.text.len();
                let color = if n > max { egui::Color32::from_rgb(0xd1, 0x24, 0x2f) } else { p.fg3 };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tf(format!("{n} / {max} byte"))).size(11.5).color(color));
                    if !self.text.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if kit::icon_btn(ui, p, "x", t("Xoá nội dung")).clicked() {
                                self.text.clear();
                            }
                        });
                    }
                });
            }
            Preset::Wifi => {
                heading(ui, p, t("Mạng Wi-Fi"));
                field(ui, p, t("Tên mạng (SSID)"), &mut self.wifi.ssid, t("Tên mạng Wi-Fi"));
                label(ui, p, t("Bảo mật"));
                kit::seg(ui, p, &mut self.wifi.sec, &[(WifiSec::Wpa, "WPA/WPA2/WPA3"), (WifiSec::Wep, "WEP"), (WifiSec::Open, t("Không mật khẩu"))]);
                if self.wifi.sec != WifiSec::Open {
                    label(ui, p, t("Mật khẩu"));
                    ui.horizontal(|ui| {
                        let w = ui.available_width() - 32.0;
                        ui.add(
                            egui::TextEdit::singleline(&mut self.wifi.password)
                                .password(!self.wifi.show)
                                .hint_text(t("Mật khẩu Wi-Fi"))
                                .desired_width(w.max(80.0))
                                .min_size(Vec2::new(0.0, 30.0))
                                .vertical_align(egui::Align::Center),
                        );
                        let (icon, tip) = if self.wifi.show { ("eye-off", t("Ẩn mật khẩu")) } else { ("eye", t("Hiện mật khẩu")) };
                        if kit::icon_btn(ui, p, icon, tip).clicked() {
                            self.wifi.show = !self.wifi.show;
                        }
                    });
                }
                ui.checkbox(&mut self.wifi.hidden, t("Mạng ẩn (không phát tên)"));
                hint(ui, p, t("Quét mã bằng camera điện thoại để kết nối ngay, không cần gõ mật khẩu."));
            }
            Preset::Contact => {
                heading(ui, p, t("Danh thiếp (vCard)"));
                two(ui, |ui| field(ui, p, t("Họ"), &mut self.contact.family, "Nguyễn"), |ui| field(ui, p, t("Tên"), &mut self.contact.given, t("Văn An")));
                two(ui, |ui| field(ui, p, t("Công ty"), &mut self.contact.org, ""), |ui| field(ui, p, t("Chức danh"), &mut self.contact.title, ""));
                two(ui, |ui| field(ui, p, t("Điện thoại"), &mut self.contact.phone, "+84 912 345 678"), |ui| field(ui, p, "Email", &mut self.contact.email, "ten@example.com"));
                field(ui, p, t("Trang web"), &mut self.contact.url, "https://");
                field(ui, p, t("Địa chỉ"), &mut self.contact.address, "");
                label(ui, p, t("Ghi chú"));
                ui.add(egui::TextEdit::multiline(&mut self.contact.note).desired_rows(2).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6)));
            }
            Preset::Email => {
                heading(ui, p, t("Thư điện tử"));
                field(ui, p, t("Người nhận"), &mut self.email.to, "ten@example.com");
                field(ui, p, t("Tiêu đề"), &mut self.email.subject, "");
                label(ui, p, t("Nội dung thư"));
                ui.add(egui::TextEdit::multiline(&mut self.email.body).desired_rows(4).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6)));
            }
            Preset::Phone => {
                heading(ui, p, t("Điện thoại / SMS"));
                field(ui, p, t("Số điện thoại"), &mut self.phone.number, "+84 912 345 678");
                label(ui, p, t("Tin nhắn SMS (tuỳ chọn)"));
                ui.add(egui::TextEdit::multiline(&mut self.phone.message).hint_text(t("Để trống để tạo mã gọi điện")).desired_rows(3).desired_width(f32::INFINITY).margin(egui::Margin::symmetric(8, 6)));
            }
        }

        if self.s.preset != Preset::Text && !payload.is_empty() {
            ui.add_space(6.0);
            label(ui, p, t("Chuỗi được mã hoá"));
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let shown: String = if payload.chars().count() > 600 { payload.chars().take(600).chain("…".chars()).collect() } else { payload.to_string() };
                ui.add(egui::Label::new(RichText::new(shown).monospace().size(11.5).color(p.fg2)).wrap());
            });
        }

        ui.add_space(14.0);
        heading(ui, p, t("Mức sửa lỗi"));
        kit::seg(ui, p, &mut self.s.ecl, &[(Ecl::L, "L · 7%"), (Ecl::M, "M · 15%"), (Ecl::Q, "Q · 25%"), (Ecl::H, "H · 30%")]);
        hint(ui, p, t("Mức cao hơn chịu được vết bẩn, nếp gấp hay logo dán lên, nhưng mã dày hơn."));

        ui.add_space(14.0);
        heading(ui, p, t("Kích thước"));
        egui::Grid::new("tb-qr-size").num_columns(2).spacing(Vec2::new(10.0, 8.0)).show(ui, |ui| {
            ui.label(RichText::new(t("Cỡ mô-đun")).color(p.fg2));
            ui.add(egui::Slider::new(&mut self.s.module_px, 1..=40).suffix(" px"));
            ui.end_row();
            ui.label(RichText::new(t("Lề")).color(p.fg2));
            ui.add(egui::Slider::new(&mut self.s.margin, 0..=16).suffix(tf(format!(" {}", t("mô-đun")))));
            ui.end_row();
        });

        ui.add_space(14.0);
        heading(ui, p, t("Màu sắc"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new(t("Mã")).color(p.fg2));
            egui::color_picker::color_edit_button_srgb(ui, &mut self.s.fg).on_hover_text(t("Màu mô-đun tối"));
            ui.add_space(8.0);
            ui.label(RichText::new(t("Nền")).color(p.fg2));
            egui::color_picker::color_edit_button_srgb(ui, &mut self.s.bg).on_hover_text(t("Màu nền và lề"));
            ui.add_space(8.0);
            if kit::icon_btn(ui, p, "swap", t("Đổi màu mã và màu nền")).clicked() {
                std::mem::swap(&mut self.s.fg, &mut self.s.bg);
            }
            if kit::icon_btn(ui, p, "refresh", t("Về đen trên trắng")).clicked() {
                self.s.fg = [0, 0, 0];
                self.s.bg = [255, 255, 255];
            }
        });
        let ratio = contrast(self.s.fg, self.s.bg);
        if ratio < 3.0 {
            warn(ui, p, &tf(format!("Độ tương phản thấp ({ratio:.1}:1): máy quét có thể không đọc được.")));
        } else if luminance(self.s.fg) > luminance(self.s.bg) {
            warn(ui, p, t("Mã đảo màu (sáng trên nền tối): một số máy quét không đọc được."));
        }
        if self.s.margin < 2 {
            warn(ui, p, t("Lề hẹp hơn 2 mô-đun có thể khó quét; chuẩn khuyên dùng 4."));
        }
        ui.add_space(10.0);
        hint(ui, p, t("Mọi thứ được tạo ngay trên máy này; không có dữ liệu nào được gửi đi."));
    }

    // --- The preview --------------------------------------------------------------------

    fn preview(&self, ui: &mut egui::Ui, p: &Palette, enc: Option<&Encoded>, height: f32) {
        let width = ui.available_width();
        match enc {
            None => {
                ui.allocate_ui(Vec2::new(width, height), |ui| {
                    ui.set_min_size(Vec2::new(width, height));
                    let help = match self.s.preset {
                        Preset::Text => t("Nhập văn bản hoặc đường dẫn để tạo mã QR."),
                        Preset::Wifi => t("Nhập tên mạng Wi-Fi để tạo mã kết nối."),
                        Preset::Contact => t("Nhập ít nhất một thông tin liên hệ."),
                        Preset::Email => t("Nhập người nhận, tiêu đề hoặc nội dung thư."),
                        Preset::Phone => t("Nhập số điện thoại."),
                    };
                    kit::empty_state(ui, p, "qr", RichText::new(t("Chưa có mã QR")).size(15.0).color(p.fg), help, |_| {});
                });
            }
            Some(Err(EncodeError::TooLong { len, max })) => {
                ui.allocate_ui(Vec2::new(width, height), |ui| {
                    ui.set_min_size(Vec2::new(width, height));
                    let help = tf(format!("{len} byte, tối đa {max} byte ở mức {}. Hãy rút gọn nội dung hoặc chọn mức sửa lỗi thấp hơn.", self.s.ecl.letter()));
                    kit::empty_state(ui, p, "alert", RichText::new(t("Nội dung quá dài cho một mã QR")).size(15.0).color(p.fg), &help, |_| {});
                });
            }
            Some(Ok(code)) => {
                let info_h = 64.0;
                let side = width.min(height - info_h).clamp(80.0, 640.0);
                ui.vertical_centered(|ui| {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
                    self.paint_code(ui, p, rect, code);
                    resp.on_hover_text(tf(format!("Phiên bản {} · mặt nạ {}", code.version, code.mask)));
                    ui.add_space(10.0);
                    let margin = self.s.margin as usize;
                    let scale = export_scale(code.size, margin, self.s.module_px as usize, MAX_EXPORT_PX);
                    let px = (code.size + 2 * margin) * scale;
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true).with_main_align(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        for s in [
                            tf(format!("Phiên bản {}", code.version)),
                            tf(format!("{0}×{0} mô-đun", code.size)),
                            tf(format!("Mức {} · ~{}%", code.ecl.letter(), code.ecl.recovery())),
                            tf(format!("{} / {} byte", code.data_len, code.capacity())),
                            tf(format!("PNG {px}×{px} px")),
                        ] {
                            kit::badge(ui, p, &s);
                        }
                    });
                    if self.saving.is_some() {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(12.0).color(p.accent));
                            ui.label(RichText::new(t("Đang lưu ảnh…")).size(11.5).color(p.fg2));
                        });
                    }
                });
            }
        }
    }

    /// Draws the code into `rect` with whole-pixel modules where it fits, on its background.
    fn paint_code(&self, ui: &egui::Ui, p: &Palette, rect: egui::Rect, code: &QrCode) {
        let margin = self.s.margin as usize;
        let total = (code.size + 2 * margin) as f32;
        let ppp = ui.ctx().pixels_per_point();
        let raw = rect.width() * ppp / total;
        let module = if raw >= 2.0 { raw.floor() / ppp } else { rect.width() / total };
        let side = module * total;
        let o = rect.center() - Vec2::splat(side / 2.0);
        let origin = egui::pos2((o.x * ppp).round() / ppp, (o.y * ppp).round() / ppp);
        let area = egui::Rect::from_min_size(origin, Vec2::splat(side));
        let fg = Color32::from_rgb(self.s.fg[0], self.s.fg[1], self.s.fg[2]);
        let bg = Color32::from_rgb(self.s.bg[0], self.s.bg[1], self.s.bg[2]);
        let painter = ui.painter();
        // A soft shadow and a hairline make the code's edge visible when its background matches the page.
        painter.rect_filled(area.translate(Vec2::new(0.0, 2.0)).expand(1.0), 4.0, Color32::from_black_alpha(if p.dark { 60 } else { 22 }));
        painter.rect(area, 3.0, bg, Stroke::new(1.0, p.border), egui::StrokeKind::Outside);
        let m0 = area.min + Vec2::splat(margin as f32 * module);
        for y in 0..code.size {
            let mut x = 0;
            while x < code.size {
                if code.get(x, y) {
                    let start = x;
                    while x < code.size && code.get(x, y) {
                        x += 1;
                    }
                    let r = egui::Rect::from_min_size(m0 + Vec2::new(start as f32 * module, y as f32 * module), Vec2::new((x - start) as f32 * module, module));
                    painter.rect_filled(r, 0.0, fg);
                } else {
                    x += 1;
                }
            }
        }
    }
}

// --- Small form helpers -------------------------------------------------------------------

fn heading(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(13.0).font(egui::FontId::new(13.0, crate::theme::semibold())).color(p.fg));
}

fn label(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.label(RichText::new(text).size(12.0).color(p.fg2));
}

fn hint(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(p.fg3)).wrap());
}

fn warn(ui: &mut egui::Ui, p: &Palette, text: &str) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
        crate::icons::paint(ui, r, "alert", 14.0, Color32::from_rgb(0xd9, 0x8a, 0x0b));
        ui.add(egui::Label::new(RichText::new(text).size(11.5).color(p.fg2)).wrap());
    });
}

/// A label over a one-line text box the full width.
fn field(ui: &mut egui::Ui, p: &Palette, name: &str, value: &mut String, hint_text: &str) -> egui::Response {
    label(ui, p, name);
    ui.add(egui::TextEdit::singleline(value).hint_text(hint_text).desired_width(f32::INFINITY).min_size(Vec2::new(0.0, 30.0)).vertical_align(egui::Align::Center))
}

/// Two fields side by side when there is room, one under the other when not.
fn two(ui: &mut egui::Ui, a: impl FnOnce(&mut egui::Ui) -> egui::Response, b: impl FnOnce(&mut egui::Ui) -> egui::Response) {
    let w = ui.available_width();
    if w < 360.0 {
        a(ui);
        b(ui);
        return;
    }
    let gap = 10.0;
    let col = (w - gap) / 2.0;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.vertical(|ui| {
            ui.set_width(col);
            a(ui);
        });
        ui.vertical(|ui| {
            ui.set_width(col);
            b(ui);
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_payload_escapes_and_orders_fields() {
        let w = Wifi { ssid: "My;Net".into(), password: r#"p:a\s,s"#.into(), sec: WifiSec::Wpa, hidden: true, show: false };
        assert_eq!(wifi_payload(&w), r#"WIFI:T:WPA;S:My\;Net;P:p\:a\\s\,s;H:true;;"#);
        let open = Wifi { ssid: "Cafe".into(), password: "ignored".into(), sec: WifiSec::Open, ..Default::default() };
        assert_eq!(wifi_payload(&open), "WIFI:T:nopass;S:Cafe;;");
        assert_eq!(wifi_payload(&Wifi::default()), "");
    }

    #[test]
    fn vcard_payload_has_the_fields() {
        let c = Contact { family: "Nguyễn".into(), given: "Văn An".into(), org: "A, B; C".into(), phone: "+84 912".into(), note: "x\ny".into(), ..Default::default() };
        let v = vcard_payload(&c);
        assert!(v.starts_with("BEGIN:VCARD\r\nVERSION:3.0\r\nN:Nguyễn;Văn An;;;\r\nFN:Nguyễn Văn An\r\n"));
        assert!(v.contains("ORG:A\\, B\\; C\r\n"));
        assert!(v.contains("TEL;TYPE=CELL:+84 912\r\n"));
        assert!(v.contains("NOTE:x\\ny\r\n"));
        assert!(v.ends_with("END:VCARD"));
        assert!(!v.contains("EMAIL"));
        assert_eq!(vcard_payload(&Contact::default()), "");
    }

    #[test]
    fn mailto_is_percent_encoded() {
        let e = Email { to: "a@b.com".into(), subject: "Xin chào & hẹn".into(), body: "l1\nl2".into() };
        assert_eq!(email_payload(&e), "mailto:a@b.com?subject=Xin%20ch%C3%A0o%20%26%20h%E1%BA%B9n&body=l1%0D%0Al2");
        assert_eq!(email_payload(&Email { to: "x@y.z".into(), ..Default::default() }), "mailto:x@y.z");
        assert_eq!(email_payload(&Email::default()), "");
    }

    #[test]
    fn phone_and_sms_payloads() {
        assert_eq!(phone_payload(&Phone { number: "+84 (912) 345-678".into(), message: String::new() }), "tel:+84912345678");
        assert_eq!(phone_payload(&Phone { number: "0912".into(), message: "Hi: there".into() }), "SMSTO:0912:Hi: there");
        assert_eq!(phone_payload(&Phone::default()), "");
    }

    #[test]
    fn rendering_sizes_and_colours() {
        let code = qr::encode(b"HELLO WORLD", Ecl::M).unwrap();
        let (side, rgb) = render_rgb(&code, 4, 3, [0, 0, 0], [255, 255, 255]);
        assert_eq!(side, (21 + 8) * 3);
        assert_eq!(rgb.len(), side * side * 3);
        // The quiet zone is background; the finder's corner is dark.
        assert_eq!(&rgb[..3], &[255, 255, 255]);
        let at = |x: usize, y: usize| &rgb[(y * side + x) * 3..(y * side + x) * 3 + 3];
        assert_eq!(at(12, 12), &[0, 0, 0]);
        assert_eq!(export_scale(177, 4, 40, 8192), 40);
        assert_eq!(export_scale(177, 16, 80, 4096), 4096 / 209);
        assert_eq!(export_scale(177, 16, 1, 10), 1);
        let svg = render_svg(&code, 4, 10, [0x11, 0x22, 0x33], [255, 255, 255]);
        assert!(svg.contains("viewBox=\"0 0 29 29\"") && svg.contains("width=\"290\"") && svg.contains("fill=\"#112233\""));
        assert!(svg.contains("M4 4h7v1h-7z"), "top row of the first finder");
    }

    #[test]
    fn contrast_and_settings() {
        assert!((contrast([0, 0, 0], [255, 255, 255]) - 21.0).abs() < 0.01);
        assert!(contrast([200, 200, 200], [255, 255, 255]) < 3.0);
        let s = Settings { module_px: 0, margin: 99, ..Default::default() }.sane();
        assert_eq!((s.module_px, s.margin), (1, 16));
        let json = serde_json::to_string(&Settings::default()).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), Settings::default());
        // Old or partial files fall back to defaults.
        assert_eq!(serde_json::from_str::<Settings>("{\"margin\":2}").unwrap().margin, 2);
    }

    #[test]
    fn payload_follows_the_preset_and_cache_reuses_the_code() {
        let mut s = State::default();
        assert_eq!(s.current().1.is_none(), true);
        s.text = "  ".into();
        assert!(s.current().1.is_none());
        s.text = "https://example.com".into();
        let (pl, r) = s.current();
        assert_eq!(pl, "https://example.com");
        let a = r.unwrap().unwrap();
        let b = s.current().1.unwrap().unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        s.s.ecl = Ecl::H;
        assert_eq!(s.current().1.unwrap().unwrap().ecl, Ecl::H);
        s.s.preset = Preset::Wifi;
        assert!(s.current().1.is_none());
        s.text = "x".repeat(3000);
        s.s.preset = Preset::Text;
        assert!(matches!(s.current().1, Some(Err(EncodeError::TooLong { .. }))));
    }
}
