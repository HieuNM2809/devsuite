//! Tiện ích › Mã QR: makes QR codes from text, links, Wi-Fi networks, contacts, e-mails, phone
//! numbers and calendar events (the forms are checked as you type), and keeps the last 30 codes
//! copied or saved. The encoder is our own (`qr` below: byte mode with UTF-8 text, versions 1–40, levels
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
        let push = |bits: &mut Vec<bool>, v: u32, n: usize| {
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

    // --- Reading a sampled code (the scanner) ---------------------------------------------

    /// GF(256) exp / log tables (α = 2, modulo 0x11D).
    fn gf_tables() -> &'static ([u8; 512], [u8; 256]) {
        static T: std::sync::OnceLock<([u8; 512], [u8; 256])> = std::sync::OnceLock::new();
        T.get_or_init(|| {
            let (mut exp, mut log) = ([0u8; 512], [0u8; 256]);
            let mut x = 1u8;
            for i in 0..255 {
                exp[i] = x;
                log[x as usize] = i as u8;
                x = gf_mul(x, 2);
            }
            for i in 255..512 {
                exp[i] = exp[i - 255];
            }
            (exp, log)
        })
    }

    fn gf_pow2(e: usize) -> u8 {
        gf_tables().0[e % 255]
    }

    fn gf_inv(x: u8) -> u8 {
        let (exp, log) = gf_tables();
        exp[255 - log[x as usize] as usize]
    }

    /// Evaluates a polynomial stored lowest degree first.
    fn poly_eval_low(p: &[u8], x: u8) -> u8 {
        p.iter().rev().fold(0u8, |acc, &c| gf_mul(acc, x) ^ c)
    }

    /// Corrects a Reed–Solomon block in place (data then `ecc_len` check codewords, generator
    /// roots α^0 …): Berlekamp–Massey, Chien search and Forney. Returns the number of codewords
    /// fixed, or None when there are too many errors.
    pub fn rs_correct(block: &mut [u8], ecc_len: usize) -> Option<usize> {
        let n = block.len();
        if ecc_len == 0 || n > 255 || ecc_len >= n {
            return Some(0);
        }
        // Syndromes S_i = r(α^i), the first codeword being the highest power.
        let synd: Vec<u8> = (0..ecc_len).map(|i| block.iter().fold(0u8, |acc, &c| gf_mul(acc, gf_pow2(i)) ^ c)).collect();
        if synd.iter().all(|&s| s == 0) {
            return Some(0);
        }
        // Berlekamp–Massey: the error locator Λ (lowest degree first).
        let (mut c, mut b) = (vec![1u8], vec![1u8]);
        let (mut l, mut m, mut bb) = (0usize, 1usize, 1u8);
        for k in 0..ecc_len {
            let mut d = synd[k];
            for i in 1..=l.min(c.len() - 1) {
                d ^= gf_mul(c[i], synd[k - i]);
            }
            if d == 0 {
                m += 1;
                continue;
            }
            let coef = gf_mul(d, gf_inv(bb));
            let mut next = c.clone();
            if next.len() < b.len() + m {
                next.resize(b.len() + m, 0);
            }
            for (i, &bv) in b.iter().enumerate() {
                next[i + m] ^= gf_mul(coef, bv);
            }
            if 2 * l <= k {
                b = c;
                l = k + 1 - l;
                bb = d;
                m = 1;
            } else {
                m += 1;
            }
            c = next;
        }
        while c.len() > 1 && *c.last().unwrap() == 0 {
            c.pop();
        }
        if l == 0 || 2 * l > ecc_len || c.len() - 1 != l {
            return None;
        }
        // Chien search: position j (power p = n-1-j) is wrong when Λ(α^-p) = 0.
        let mut errs = Vec::new();
        for j in 0..n {
            let p = n - 1 - j;
            let x_inv = gf_pow2(255 - p % 255);
            if poly_eval_low(&c, x_inv) == 0 {
                errs.push((j, p));
            }
        }
        if errs.len() != l {
            return None;
        }
        // Forney: Ω = S·Λ mod x^(2t); e = X·Ω(X⁻¹) / Λ'(X⁻¹).
        let mut omega = vec![0u8; ecc_len];
        for (i, &s) in synd.iter().enumerate() {
            for (j, &cv) in c.iter().enumerate() {
                if i + j < ecc_len {
                    omega[i + j] ^= gf_mul(s, cv);
                }
            }
        }
        let deriv: Vec<u8> = (1..c.len()).map(|i| if i % 2 == 1 { c[i] } else { 0 }).collect();
        for &(j, p) in &errs {
            let x = gf_pow2(p);
            let x_inv = gf_inv(x);
            let den = poly_eval_low(&deriv, x_inv);
            if den == 0 {
                return None;
            }
            let num = gf_mul(x, poly_eval_low(&omega, x_inv));
            block[j] ^= gf_mul(num, gf_inv(den));
        }
        let ok = (0..ecc_len).all(|i| block.iter().fold(0u8, |acc, &c| gf_mul(acc, gf_pow2(i)) ^ c) == 0);
        ok.then_some(errs.len())
    }

    /// The level and mask whose format bits are nearest to `bits` (at most 3 bits off).
    fn nearest_format(bits: &[u32]) -> Option<(Ecl, u8)> {
        let mut best: Option<(u32, Ecl, u8)> = None;
        for &e in &Ecl::ALL {
            for m in 0..8u8 {
                let f = format_bits(e, m);
                for &b in bits {
                    let d = (f ^ b).count_ones();
                    if best.is_none_or(|x| d < x.0) {
                        best = Some((d, e, m));
                    }
                }
            }
        }
        best.filter(|b| b.0 <= 3).map(|b| (b.1, b.2))
    }

    /// Reads the data of a sampled `n`×`n` module grid (true = dark): tolerant format bits, every
    /// block corrected with Reed–Solomon, then the numeric, alphanumeric, byte and ECI segments.
    /// Returns the bytes and the number of codewords that had to be corrected.
    pub fn read_matrix(m: &[bool], n: usize) -> Result<(Vec<u8>, usize), String> {
        if n < 21 || n > 177 || (n - 17) % 4 != 0 || m.len() != n * n {
            return Err("bad size".into());
        }
        let version = ((n - 17) / 4) as u8;
        let g = |x: usize, y: usize| m[y * n + x] as u32;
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
        let (ecl, mask) = nearest_format(&[f1, f2]).ok_or("format bits do not decode")?;
        let mut grid = Grid::new(version);
        grid.draw_function_patterns();
        let pos = grid.data_positions();
        let raw_len = total_codewords(version);
        let mut raw = vec![0u8; raw_len];
        for (i, &idx) in pos.iter().enumerate().take(raw_len * 8) {
            let (x, y) = (idx % n, idx / n);
            if m[idx] ^ mask_bit(mask, x, y) {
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
        let mut data = Vec::new();
        let mut fixed = 0;
        for b in &mut bl {
            fixed += rs_correct(b, ecc_len).ok_or("too many errors")?;
            data.extend_from_slice(&b[..b.len() - ecc_len]);
        }
        Ok((parse_segments(&data, version)?, fixed))
    }

    /// The bytes of the segments in the data codewords.
    pub fn parse_segments(data: &[u8], version: u8) -> Result<Vec<u8>, String> {
        let total = data.len() * 8;
        let mut at = 0usize;
        let mut read = |k: usize| -> Option<u32> {
            if at + k > total {
                return None;
            }
            let v = (0..k).fold(0u32, |a, i| a << 1 | ((data[(at + i) >> 3] >> (7 - ((at + i) & 7))) & 1) as u32);
            at += k;
            Some(v)
        };
        let size_class = if version <= 9 { 0 } else if version <= 26 { 1 } else { 2 };
        const ALNUM: &[u8; 45] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:";
        let mut out = Vec::new();
        loop {
            let Some(mode) = read(4) else { break };
            match mode {
                0 => break,
                0b0001 => {
                    let mut len = read([10, 12, 14][size_class]).ok_or("truncated")? as usize;
                    while len >= 3 {
                        out.extend(format!("{:03}", read(10).ok_or("truncated")?).bytes());
                        len -= 3;
                    }
                    if len == 2 {
                        out.extend(format!("{:02}", read(7).ok_or("truncated")?).bytes());
                    } else if len == 1 {
                        out.extend(format!("{}", read(4).ok_or("truncated")?).bytes());
                    }
                }
                0b0010 => {
                    let mut len = read([9, 11, 13][size_class]).ok_or("truncated")? as usize;
                    while len >= 2 {
                        let v = read(11).ok_or("truncated")? as usize;
                        out.push(*ALNUM.get(v / 45).ok_or("bad character")?);
                        out.push(*ALNUM.get(v % 45).ok_or("bad character")?);
                        len -= 2;
                    }
                    if len == 1 {
                        out.push(*ALNUM.get(read(6).ok_or("truncated")? as usize).ok_or("bad character")?);
                    }
                }
                0b0100 => {
                    let len = read([8, 16, 16][size_class]).ok_or("truncated")?;
                    for _ in 0..len {
                        out.push(read(8).ok_or("truncated")? as u8);
                    }
                }
                0b0111 => {
                    // ECI designator: 1, 2 or 3 bytes; the text is taken as UTF-8 anyway.
                    let first = read(8).ok_or("truncated")?;
                    if first & 0x80 != 0 {
                        read(if first & 0x40 == 0 { 8 } else { 16 }).ok_or("truncated")?;
                    }
                }
                0b0011 => {
                    read(16).ok_or("truncated")?;
                }
                0b0101 => {}
                0b1001 => {
                    read(8).ok_or("truncated")?;
                }
                _ => return Err("unsupported segment mode".into()),
            }
        }
        Ok(out)
    }

    /// The module grid of a code (for the scanner's tests).
    #[cfg(test)]
    pub fn modules_of(code: &QrCode) -> Vec<bool> {
        code.modules.clone()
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
// The scanner: finds a code in a picture and reads it
// ---------------------------------------------------------------------------------------------

pub mod scan {
    use super::qr;

    /// A finder pattern candidate: centre, module size, and how many scan lines confirmed it.
    #[derive(Clone, Copy, Debug)]
    struct Finder {
        x: f32,
        y: f32,
        module: f32,
        hits: u32,
    }

    /// Otsu's threshold of a grey image.
    pub fn otsu(gray: &[u8]) -> u8 {
        let mut hist = [0u64; 256];
        for &v in gray {
            hist[v as usize] += 1;
        }
        let total = gray.len().max(1) as f64;
        let sum: f64 = hist.iter().enumerate().map(|(i, &c)| i as f64 * c as f64).sum();
        let (mut sum_b, mut w_b, mut best, mut thr) = (0.0, 0.0, -1.0, 127u8);
        for (i, &c) in hist.iter().enumerate() {
            w_b += c as f64;
            if w_b == 0.0 {
                continue;
            }
            let w_f = total - w_b;
            if w_f == 0.0 {
                break;
            }
            sum_b += i as f64 * c as f64;
            let (m_b, m_f) = (sum_b / w_b, (sum - sum_b) / w_f);
            let between = w_b * w_f * (m_b - m_f) * (m_b - m_f);
            if between > best {
                best = between;
                thr = i as u8;
            }
        }
        thr
    }

    /// Dark where below the global threshold.
    fn binarize_global(gray: &[u8], thr: u8) -> Vec<bool> {
        gray.iter().map(|&v| v <= thr).collect()
    }

    /// Dark where clearly darker than the local mean (uneven light in photos).
    fn binarize_local(gray: &[u8], w: usize, h: usize) -> Vec<bool> {
        let r = (w.max(h) / 16).max(8);
        let mut integ = vec![0u64; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0u64;
            for x in 0..w {
                row += gray[y * w + x] as u64;
                integ[(y + 1) * (w + 1) + x + 1] = integ[y * (w + 1) + x + 1] + row;
            }
        }
        let mut out = vec![false; w * h];
        for y in 0..h {
            let (y0, y1) = (y.saturating_sub(r), (y + r + 1).min(h));
            for x in 0..w {
                let (x0, x1) = (x.saturating_sub(r), (x + r + 1).min(w));
                let s = integ[y1 * (w + 1) + x1] + integ[y0 * (w + 1) + x0] - integ[y0 * (w + 1) + x1] - integ[y1 * (w + 1) + x0];
                let mean = s as f32 / ((x1 - x0) * (y1 - y0)) as f32;
                out[y * w + x] = (gray[y * w + x] as f32) < mean * 0.88;
            }
        }
        out
    }

    /// Whether five runs look like a finder's 1:1:3:1:1; gives the module size.
    fn finder_ratio(r: &[usize; 5]) -> Option<f32> {
        let total: usize = r.iter().sum();
        if total < 7 || r.iter().any(|&v| v == 0) {
            return None;
        }
        let m = total as f32 / 7.0;
        let tol = m * 0.7;
        let ok = (r[0] as f32 - m).abs() < tol && (r[1] as f32 - m).abs() < tol && (r[2] as f32 - 3.0 * m).abs() < 3.0 * tol && (r[3] as f32 - m).abs() < tol && (r[4] as f32 - m).abs() < tol;
        ok.then_some(m)
    }

    /// The finder runs through (cx, cy) along the unit direction (ux, uy), one pixel a step: the
    /// centre's offset along it and the module size, when they keep the 1:1:3:1:1 shape.
    fn cross_check(bin: &[bool], w: usize, h: usize, cx: f32, cy: f32, ux: f32, uy: f32, max_run: usize) -> Option<(f32, f32)> {
        let at = |k: isize| -> Option<bool> {
            let (x, y) = ((cx + k as f32 * ux).floor(), (cy + k as f32 * uy).floor());
            (x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h).then(|| bin[y as usize * w + x as usize])
        };
        if at(0) != Some(true) {
            return None;
        }
        let mut runs = [0usize; 5];
        // Back from the centre: centre (2), then light (1), then dark (0).
        let mut k = 0isize;
        for (slot, want) in [(2usize, true), (1, false), (0, true)] {
            while at(-k) == Some(want) && runs[slot] <= max_run {
                runs[slot] += 1;
                k += 1;
            }
            if runs[slot] == 0 || runs[slot] > max_run {
                return None;
            }
        }
        let back = runs[2];
        k = 1;
        let mut fwd_center = 0usize;
        while at(k) == Some(true) && fwd_center <= max_run {
            fwd_center += 1;
            k += 1;
        }
        runs[2] += fwd_center;
        for (slot, want) in [(3usize, false), (4, true)] {
            while at(k) == Some(want) && runs[slot] <= max_run {
                runs[slot] += 1;
                k += 1;
            }
            if runs[slot] == 0 || runs[slot] > max_run {
                return None;
            }
        }
        let m = finder_ratio(&runs)?;
        // The centre of the middle run (steps -(back-1) ..= fwd), from the start point.
        Some(((fwd_center as f32 - back as f32 + 1.0) / 2.0, m))
    }

    /// The finder's module size along a direction (the 1:1:3:1:1 span over 7).
    fn module_along(bin: &[bool], w: usize, h: usize, f: &Finder, ux: f32, uy: f32) -> Option<f32> {
        cross_check(bin, w, h, f.x, f.y, ux, uy, (f.module * 8.0).ceil() as usize + 2).map(|r| r.1)
    }

    fn find_finders(bin: &[bool], w: usize, h: usize) -> Vec<Finder> {
        let mut found: Vec<Finder> = Vec::new();
        let step = (h / 600).max(1);
        // Sixteen directions: the 1:1:3:1:1 ratio holds along any line through a finder's centre.
        let dirs: Vec<(f32, f32)> = (0..16).map(|i| {
            let a = i as f32 * std::f32::consts::PI / 16.0;
            (a.cos(), a.sin())
        }).collect();
        let mut y = 0;
        while y < h {
            let row = &bin[y * w..(y + 1) * w];
            // Run lengths of the row, starting with the colour of the first pixel.
            let mut runs: Vec<(bool, usize, usize)> = Vec::new();
            let mut x = 0;
            while x < w {
                let c = row[x];
                let s = x;
                while x < w && row[x] == c {
                    x += 1;
                }
                runs.push((c, s, x - s));
            }
            for i in 0..runs.len().saturating_sub(4) {
                if !runs[i].0 {
                    continue;
                }
                let r = [runs[i].2, runs[i + 1].2, runs[i + 2].2, runs[i + 3].2, runs[i + 4].2];
                let Some(m) = finder_ratio(&r) else { continue };
                let cx = runs[i + 2].1 as f32 + runs[i + 2].2 as f32 / 2.0;
                let max_run = (m * 6.0).ceil() as usize + 2;
                let Some((dy, _)) = cross_check(bin, w, h, cx, y as f32 + 0.5, 0.0, 1.0, max_run) else { continue };
                let cy = y as f32 + 0.5 + dy;
                let Some((dx, _)) = cross_check(bin, w, h, cx, cy, 1.0, 0.0, max_run) else { continue };
                let cx = cx + dx;
                // Every direction must agree: rules out text, photos and data modules.
                let mut sizes = Vec::with_capacity(dirs.len());
                for &(ux, uy) in &dirs {
                    match cross_check(bin, w, h, cx, cy, ux, uy, max_run * 2) {
                        Some((_, mm)) => sizes.push(mm),
                        None => break,
                    }
                }
                if sizes.len() < dirs.len() {
                    continue;
                }
                // Along a module axis the span is shortest.
                let module = sizes.iter().cloned().fold(f32::MAX, f32::min);
                if let Some(f) = found.iter_mut().find(|f| (f.x - cx).abs() < f.module * 2.0 && (f.y - cy).abs() < f.module * 2.0 && (f.module - module).abs() < f.module.max(module) * 0.5) {
                    let n = f.hits as f32;
                    f.x = (f.x * n + cx) / (n + 1.0);
                    f.y = (f.y * n + cy) / (n + 1.0);
                    f.module = (f.module * n + module) / (n + 1.0);
                    f.hits += 1;
                } else {
                    found.push(Finder { x: cx, y: cy, module, hits: 1 });
                }
            }
            y += step;
        }
        found.sort_by(|a, b| b.hits.cmp(&a.hits));
        found.truncate(12);
        found
    }
    /// The three finders as (top-left, top-right, bottom-left), best-shaped triple first.
    fn pick_triples(f: &[Finder]) -> Vec<[Finder; 3]> {
        let mut out: Vec<(f32, [Finder; 3])> = Vec::new();
        for i in 0..f.len() {
            for j in i + 1..f.len() {
                for k in j + 1..f.len() {
                    let pts = [f[i], f[j], f[k]];
                    let ms: Vec<f32> = pts.iter().map(|p| p.module).collect();
                    let (mn, mx) = (ms.iter().cloned().fold(f32::MAX, f32::min), ms.iter().cloned().fold(0.0, f32::max));
                    if mx > mn * 1.6 {
                        continue;
                    }
                    let d = |a: &Finder, b: &Finder| ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
                    let sides = [d(&pts[1], &pts[2]), d(&pts[0], &pts[2]), d(&pts[0], &pts[1])];
                    // The corner is opposite the longest side.
                    let c = (0..3).max_by(|&a, &b| sides[a].total_cmp(&sides[b])).unwrap();
                    let (tl, mut a, mut b) = (pts[c], pts[(c + 1) % 3], pts[(c + 2) % 3]);
                    let (da, db) = (d(&tl, &a), d(&tl, &b));
                    if da < mn * 7.0 || db < mn * 7.0 {
                        continue;
                    }
                    let cross = (a.x - tl.x) * (b.y - tl.y) - (a.y - tl.y) * (b.x - tl.x);
                    if cross < 0.0 {
                        std::mem::swap(&mut a, &mut b);
                    }
                    let cos = ((a.x - tl.x) * (b.x - tl.x) + (a.y - tl.y) * (b.y - tl.y)) / (da * db);
                    let score = cos.abs() * 4.0 + (da - db).abs() / da.max(db) * 2.0 + (mx - mn) / mx;
                    if cos.abs() < 0.35 && (da - db).abs() / da.max(db) < 0.35 {
                        out.push((score, [tl, a, b]));
                    }
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out.into_iter().map(|x| x.1).take(4).collect()
    }

    /// Samples an n×n grid with the affine map given by the three finder centres.
    fn sample(bin: &[bool], w: usize, h: usize, t: &[Finder; 3], n: usize) -> Vec<bool> {
        let [tl, tr, bl] = *t;
        let span = (n - 7) as f32;
        let (ux, uy) = ((tr.x - tl.x) / span, (tr.y - tl.y) / span);
        let (vx, vy) = ((bl.x - tl.x) / span, (bl.y - tl.y) / span);
        let at = |x: f32, y: f32| -> bool {
            let (xi, yi) = (x.floor() as isize, y.floor() as isize);
            xi >= 0 && yi >= 0 && (xi as usize) < w && (yi as usize) < h && bin[yi as usize * w + xi as usize]
        };
        let mut out = vec![false; n * n];
        for my in 0..n {
            for mx in 0..n {
                let (u, v) = (mx as f32 + 0.5 - 3.5, my as f32 + 0.5 - 3.5);
                let (x, y) = (tl.x + u * ux + v * vx, tl.y + u * uy + v * vy);
                // A small majority vote around the module centre.
                let q = 0.22;
                let votes = [(0.0, 0.0), (-q, -q), (q, -q), (-q, q), (q, q)]
                    .iter()
                    .filter(|(du, dv)| at(x + du * ux + dv * vx, y + du * uy + dv * vy))
                    .count();
                out[my * n + mx] = votes >= 3;
            }
        }
        out
    }

    /// Reads one code from a grey image (row-major, `w`×`h`): text bytes and corrected codewords.
    pub fn scan_gray(gray: &[u8], w: usize, h: usize) -> Result<(Vec<u8>, usize), String> {
        if w < 21 || h < 21 || gray.len() != w * h {
            return Err("image too small".into());
        }
        let thr = otsu(gray);
        let global = binarize_global(gray, thr);
        let mut tries = vec![global.clone()];
        tries.push(binarize_local(gray, w, h));
        // Light-on-dark codes.
        tries.push(global.iter().map(|b| !b).collect());
        let mut last = String::from("no code found");
        for bin in &tries {
            let finders = find_finders(bin, w, h);
            for t in pick_triples(&finders) {
                let d = |a: &Finder, b: &Finder| ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
                let (dh, dv_) = (d(&t[0], &t[1]), d(&t[0], &t[2]));
                // Module sizes measured along the code's own axes.
                let (hx, hy) = ((t[1].x - t[0].x) / dh, (t[1].y - t[0].y) / dh);
                let (vx, vy) = ((t[2].x - t[0].x) / dv_, (t[2].y - t[0].y) / dv_);
                let avg = |a: Option<f32>, b: Option<f32>, fallback: f32| match (a, b) {
                    (Some(a), Some(b)) => (a + b) / 2.0,
                    (Some(a), None) | (None, Some(a)) => a,
                    _ => fallback,
                };
                let mh = avg(module_along(bin, w, h, &t[0], hx, hy), module_along(bin, w, h, &t[1], hx, hy), t[0].module);
                let mv = avg(module_along(bin, w, h, &t[0], vx, vy), module_along(bin, w, h, &t[2], vx, vy), t[0].module);
                let est = ((dh / mh + dv_ / mv) / 2.0).round() as i64 + 7;
                let v0 = ((est - 17) as f32 / 4.0).round() as i64;
                for dv in [0i64, -1, 1, -2, 2] {
                    let v = v0 + dv;
                    if !(1..=40).contains(&v) {
                        continue;
                    }
                    let n = (17 + 4 * v) as usize;
                    let grid = sample(bin, w, h, &t, n);
                    match qr::read_matrix(&grid, n) {
                        Ok(r) => return Ok(r),
                        Err(e) => last = e,
                    }
                }
            }
        }
        Err(last)
    }

    /// The first try's longest side: fast, and enough for a code that fills a good part of it.
    pub const SCAN_FAST: u32 = 1600;
    /// The longest side ever scanned: a 100-megapixel photo is not scanned at full size (that
    /// would take gigabytes and minutes), but at this size small codes still have pixels.
    pub const SCAN_MAX: u32 = 4000;

    /// The longest sides tried, in order, for a picture whose longest side is `max`.
    pub fn scan_sides(max: u32) -> Vec<u32> {
        if max <= SCAN_FAST {
            vec![max]
        } else {
            vec![SCAN_FAST, max.min(SCAN_MAX)]
        }
    }

    /// The picture in gray, transparent parts laid on white: a black code on a transparent
    /// background (a common PNG export) would otherwise turn all black.
    pub fn gray_on_white(img: &image::DynamicImage) -> image::GrayImage {
        if !img.color().has_alpha() {
            return img.to_luma8();
        }
        let rgba = img.to_rgba8();
        let px = rgba.pixels().map(|p| {
            let [r, g, b, a] = p.0;
            let l = (r as u32 * 2126 + g as u32 * 7152 + b as u32 * 722 + 5000) / 10000;
            let a = a as u32;
            ((l * a + 255 * (255 - a) + 127) / 255) as u8
        });
        image::GrayImage::from_raw(rgba.width(), rgba.height(), px.collect()).unwrap_or_else(|| img.to_luma8())
    }

    /// Reads a code from a picture; large pictures are scaled down first.
    pub fn scan_image(img: &image::DynamicImage) -> Result<String, String> {
        let g = gray_on_white(img);
        let max = g.width().max(g.height());
        let mut err = String::from("image too small");
        for side in scan_sides(max) {
            let resized;
            let a = if side == max {
                &g
            } else {
                let k = side as f32 / max as f32;
                let (w, h) = (((g.width() as f32 * k) as u32).max(1), ((g.height() as f32 * k) as u32).max(1));
                resized = image::imageops::resize(&g, w, h, image::imageops::FilterType::Triangle);
                &resized
            };
            match scan_gray(a.as_raw(), a.width() as usize, a.height() as usize) {
                Ok((bytes, _)) => return Ok(String::from_utf8(bytes.clone()).unwrap_or_else(|_| bytes.iter().map(|&b| b as char).collect())),
                Err(e) => err = e,
            }
        }
        Err(err)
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
    /// A calendar event (iCalendar VEVENT).
    Event,
    /// One code per line of text, saved to a folder.
    Batch,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum WifiSec {
    #[default]
    Wpa,
    Wep,
    Open,
}

#[derive(Default, Clone)]
struct Wifi {
    ssid: String,
    password: String,
    sec: WifiSec,
    hidden: bool,
    show: bool,
}

#[derive(Default, Clone, PartialEq, Debug)]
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

#[derive(Default, Clone, PartialEq, Debug)]
struct Email {
    to: String,
    subject: String,
    body: String,
}

#[derive(Default, Clone, PartialEq, Debug)]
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
    // Without a name, phones list the card as "No name": the company, phone or e-mail names it.
    let full = if full.is_empty() { [&c.org, &c.phone, &c.email].into_iter().map(|s| vcard_escape(s)).find(|s| !s.is_empty()).unwrap_or_default() } else { full };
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

#[derive(Default, Clone, PartialEq, Debug)]
struct Event {
    title: String,
    location: String,
    /// "2025-12-31 09:00" or "31/12/2025 09:00" (a date alone for an all-day event).
    start: String,
    end: String,
    all_day: bool,
    note: String,
}

/// A time as typed: ISO ("2025-12-31 09:00", "2025-12-31T09:00") or day first ("31/12/2025
/// 09:00"). An all-day event takes a date alone (a time after it is ignored); a timed one needs
/// the time.
fn parse_when(s: &str, all_day: bool) -> Option<chrono::NaiveDateTime> {
    use chrono::{NaiveDate, NaiveDateTime};
    let s = s.trim();
    let date = |d: &str| ["%Y-%m-%d", "%d/%m/%Y", "%d-%m-%Y"].iter().find_map(|f| NaiveDate::parse_from_str(d, f).ok());
    // %Y also takes signed years far outside a calendar's range ("+262142"): only 1..=9999.
    let in_range = |t: &NaiveDateTime| {
        use chrono::Datelike;
        (1..=9999).contains(&t.year())
    };
    if all_day {
        let d = s.split([' ', 'T']).next().unwrap_or("");
        return date(d).and_then(|d| d.and_hms_opt(0, 0, 0)).filter(in_range);
    }
    ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%d/%m/%Y %H:%M", "%d-%m-%Y %H:%M"].iter().find_map(|f| NaiveDateTime::parse_from_str(s, f).ok()).filter(in_range)
}

/// An iCalendar VEVENT (what phone cameras offer to add to the calendar); empty without a valid
/// start. All-day events end the day after their last day, as iCalendar counts.
fn event_payload(e: &Event) -> String {
    let Some(start) = parse_when(&e.start, e.all_day) else { return String::new() };
    let end = parse_when(&e.end, e.all_day).filter(|t| *t >= start);
    let mut v = String::from("BEGIN:VEVENT\r\n");
    if !e.title.trim().is_empty() {
        v.push_str(&format!("SUMMARY:{}\r\n", vcard_escape(&e.title)));
    }
    if e.all_day {
        // The day after never overflows (succ_opt, not `+ 1 day`, which panics at chrono's max).
        let Some(after) = end.unwrap_or(start).date().succ_opt() else { return String::new() };
        v.push_str(&format!("DTSTART;VALUE=DATE:{}\r\n", start.format("%Y%m%d")));
        v.push_str(&format!("DTEND;VALUE=DATE:{}\r\n", after.format("%Y%m%d")));
    } else {
        v.push_str(&format!("DTSTART:{}\r\n", start.format("%Y%m%dT%H%M%S")));
        if let Some(end) = end {
            v.push_str(&format!("DTEND:{}\r\n", end.format("%Y%m%dT%H%M%S")));
        }
    }
    if !e.location.trim().is_empty() {
        v.push_str(&format!("LOCATION:{}\r\n", vcard_escape(&e.location)));
    }
    if !e.note.trim().is_empty() {
        v.push_str(&format!("DESCRIPTION:{}\r\n", vcard_escape(&e.note)));
    }
    v.push_str("END:VEVENT");
    v
}

// --- Reading codes back into their form ---------------------------------------------------

/// The contents of a contact, e-mail, phone or event code, ready to edit (Wi-Fi has its own
/// reader, [`wifi_from_payload`]).
#[derive(Clone, PartialEq, Debug)]
enum Filled {
    Contact(Contact),
    Email(Email),
    Phone(Phone),
    Event(Event),
}

impl Filled {
    fn payload(&self) -> String {
        match self {
            Filled::Contact(c) => vcard_payload(c),
            Filled::Email(e) => email_payload(e),
            Filled::Phone(p) => phone_payload(p),
            Filled::Event(e) => event_payload(e),
        }
    }
}

/// Reads a code's text into the form that makes such codes; None when no form fits or nothing
/// would be filled in. What the forms have no box for is left out.
fn filled_from_payload(payload: &str) -> Option<Filled> {
    let text = payload.trim();
    let starts = |head: &str| text.get(..head.len()).filter(|h| h.eq_ignore_ascii_case(head)).map(|_| &text[head.len()..]);
    let f = if starts("BEGIN:VCARD").is_some() {
        Filled::Contact(contact_from_vcard(text)?)
    } else if starts("BEGIN:VEVENT").is_some() || starts("BEGIN:VCALENDAR").is_some() {
        Filled::Event(event_from_ical(text)?)
    } else if let Some(rest) = starts("mailto:") {
        Filled::Email(email_from_mailto(rest))
    } else if let Some(rest) = starts("tel:") {
        Filled::Phone(Phone { number: unpct(rest.split(';').next().unwrap_or("")), message: String::new() })
    } else if let Some(rest) = starts("smsto:") {
        let (number, message) = rest.split_once(':').unwrap_or((rest, ""));
        Filled::Phone(Phone { number: number.into(), message: message.into() })
    } else if let Some(rest) = starts("sms:") {
        let (number, query) = rest.split_once('?').unwrap_or((rest, ""));
        let message = query.split('&').filter_map(|q| q.split_once('=')).find(|(k, _)| k.eq_ignore_ascii_case("body")).map(|(_, v)| unpct(v)).unwrap_or_default();
        Filled::Phone(Phone { number: unpct(number), message })
    } else {
        return None;
    };
    // Several numbers (or a message glued on with "&"): the form keeps only the digits and would
    // join them into one wrong number.
    if matches!(&f, Filled::Phone(p) if p.number.contains([',', ';', '&'])) {
        return None;
    }
    (!f.payload().is_empty()).then_some(f)
}

/// Undoes percent-encoding; a "%" without two hex digits after it stays as it is.
fn unpct(s: &str) -> String {
    let b = s.as_bytes();
    let hex = |c: Option<&u8>| c.and_then(|c| (*c as char).to_digit(16));
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(b.get(i + 1)), hex(b.get(i + 2))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn email_from_mailto(rest: &str) -> Email {
    let (to, query) = rest.split_once('?').unwrap_or((rest, ""));
    let mut e = Email { to: unpct(to), ..Default::default() };
    for (k, v) in query.split('&').filter_map(|q| q.split_once('=')) {
        if k.eq_ignore_ascii_case("subject") {
            e.subject = unpct(v);
        } else if k.eq_ignore_ascii_case("body") {
            e.body = unpct(v).replace("\r\n", "\n");
        }
    }
    e
}

/// The `NAME;PARAMS:value` lines of a vCard or iCalendar text as (name in capitals without a
/// group, parameters in capitals, value still escaped); folded lines are joined.
fn card_lines(text: &str) -> Vec<(String, String, String)> {
    let mut lines: Vec<String> = Vec::new();
    for l in text.lines() {
        match (l.strip_prefix([' ', '\t']), lines.last_mut()) {
            (Some(more), Some(last)) => last.push_str(more),
            _ => lines.push(l.to_string()),
        }
    }
    lines
        .iter()
        .filter_map(|l| {
            let (key, value) = l.split_once(':')?;
            let (name, params) = key.split_once(';').unwrap_or((key, ""));
            let name = name.rsplit('.').next().unwrap_or(name);
            Some((name.trim().to_ascii_uppercase(), params.to_ascii_uppercase(), value.to_string()))
        })
        .collect()
}

/// The parts of a vCard value between unescaped ";", with the escapes undone.
fn card_parts(s: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        let last = parts.last_mut().unwrap();
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => last.push('\n'),
                Some(c) => last.push(c),
                None => {}
            },
            ';' => parts.push(String::new()),
            c => last.push(c),
        }
    }
    parts
}

/// A vCard value that is one text: a ";" its maker forgot to escape belongs to it.
fn card_plain(s: &str) -> String {
    card_parts(s).join(";").trim().to_string()
}

/// A vCard value made of parts (company, address): those that are not empty, joined by ", ".
fn card_text(s: &str) -> String {
    card_parts(s).iter().map(|x| x.trim()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ")
}

fn contact_from_vcard(text: &str) -> Option<Contact> {
    let lines = card_lines(text);
    // vCard 2.1 writes accents as =C3=A9: better no form than garbled names.
    if lines.iter().any(|l| l.1.contains("QUOTED-PRINTABLE")) {
        return None;
    }
    // The first line of a kind that is not empty: a card may list several phones.
    let get = |name: &str| lines.iter().filter(|l| l.0 == name).map(|l| l.2.as_str()).find(|v| !card_text(v).is_empty()).unwrap_or("");
    let n = card_parts(get("N"));
    let part = |i: usize| n.get(i).map(|s| s.trim()).unwrap_or("");
    let mut c = Contact {
        family: part(0).into(),
        given: [part(1), part(2)].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" "),
        org: card_text(get("ORG")),
        title: card_plain(get("TITLE")),
        phone: card_plain(get("TEL")),
        email: card_plain(get("EMAIL")),
        url: card_plain(get("URL")),
        address: card_text(get("ADR")),
        note: card_plain(get("NOTE")),
    };
    // Some phones write "tel:" links as the number.
    if let Some(p) = c.phone.strip_prefix("tel:") {
        c.phone = p.split(';').next().unwrap_or("").to_string();
    }
    let full = card_plain(get("FN"));
    // Our own nameless cards repeat the company, phone or e-mail as FN: that is no name.
    if c.family.is_empty() && c.given.is_empty() && ![&c.org, &c.phone, &c.email].contains(&&full) {
        c.given = full;
    }
    Some(c)
}

/// The first event of an iCalendar text. None without a start this can read, or with a named
/// time zone (its hours would silently mean this machine's zone).
fn event_from_ical(text: &str) -> Option<Event> {
    let all = card_lines(text);
    let from = all.iter().position(|l| l.0 == "BEGIN" && l.2.trim().eq_ignore_ascii_case("VEVENT"))?;
    // Only the event's own lines: a reminder inside it (VALARM) has a DESCRIPTION too.
    let mut depth = 0;
    let mut lines = Vec::new();
    for l in &all[from + 1..] {
        match l.0.as_str() {
            "BEGIN" => depth += 1,
            "END" if depth == 0 => break,
            "END" => depth -= 1,
            _ if depth == 0 => lines.push(l),
            _ => {}
        }
    }
    let get = |name: &str| lines.iter().find(|l| l.0 == name);
    let text_of = |name: &str| get(name).map(|l| card_plain(&l.2)).unwrap_or_default();
    let (_, params, start) = get("DTSTART")?;
    if params.contains("TZID") {
        return None;
    }
    let start = start.trim();
    let all_day = !start.contains('T');
    let shown = |t: chrono::NaiveDateTime| {
        use chrono::Timelike;
        t.format(if all_day { "%Y-%m-%d" } else if t.second() != 0 { "%Y-%m-%d %H:%M:%S" } else { "%Y-%m-%d %H:%M" }).to_string()
    };
    let start = ical_time(start)?;
    let mut end = get("DTEND").and_then(|l| ical_time(l.2.trim()));
    if all_day {
        // iCalendar's end is the day after the last one.
        end = end.and_then(|e| e.date().pred_opt()).and_then(|d| d.and_hms_opt(0, 0, 0)).filter(|e| *e > start);
    }
    Some(Event { title: text_of("SUMMARY"), location: text_of("LOCATION"), start: shown(start), end: end.map(shown).unwrap_or_default(), all_day, note: text_of("DESCRIPTION") })
}

/// "20251231", "20251231T090000" or "20251231T020000Z" (UTC, turned into this machine's time).
fn ical_time(s: &str) -> Option<chrono::NaiveDateTime> {
    use chrono::{NaiveDate, NaiveDateTime};
    if !s.contains('T') {
        return NaiveDate::parse_from_str(s, "%Y%m%d").ok()?.and_hms_opt(0, 0, 0);
    }
    let t = NaiveDateTime::parse_from_str(s.trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()?;
    Some(if s.ends_with('Z') { t.and_utc().with_timezone(&chrono::Local).naive_local() } else { t })
}

// --- Checking the forms -------------------------------------------------------------------

/// Something in a form that makes a code that will not work as meant.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Issue {
    SsidTooLong,
    NoPassword,
    WpaTooShort,
    WpaTooLong,
    WepLength,
    EmailBad,
    PhoneBad,
    UrlNoScheme,
    TitleEmpty,
    StartBad,
    EndBad,
    EndBeforeStart,
}

impl Issue {
    #[cfg(test)]
    const ALL_FOR_TEST: [Issue; 12] = [
        Issue::SsidTooLong,
        Issue::NoPassword,
        Issue::WpaTooShort,
        Issue::WpaTooLong,
        Issue::WepLength,
        Issue::EmailBad,
        Issue::PhoneBad,
        Issue::UrlNoScheme,
        Issue::TitleEmpty,
        Issue::StartBad,
        Issue::EndBad,
        Issue::EndBeforeStart,
    ];

    fn text(self) -> &'static str {
        match self {
            Issue::SsidTooLong => t("Tên mạng dài quá 32 byte: điện thoại sẽ không tìm thấy mạng."),
            Issue::NoPassword => t("Chưa nhập mật khẩu; nếu mạng không có mật khẩu hãy chọn “Không mật khẩu”."),
            Issue::WpaTooShort => t("Mật khẩu WPA cần ít nhất 8 ký tự."),
            Issue::WpaTooLong => t("Mật khẩu WPA dài tối đa 63 ký tự (hoặc đúng 64 chữ số hex)."),
            Issue::WepLength => t("Khoá WEP phải dài 5 hoặc 13 ký tự, hoặc 10 hoặc 26 chữ số hex."),
            Issue::EmailBad => t("Địa chỉ email không hợp lệ."),
            Issue::PhoneBad => t("Số điện thoại có ký tự không phải số (chỉ giữ số, +, * và #)."),
            Issue::UrlNoScheme => t("Trang web nên bắt đầu bằng https:// để điện thoại mở được."),
            Issue::TitleEmpty => t("Nên có tiêu đề sự kiện."),
            Issue::StartBad => t("Thời gian bắt đầu chưa đúng dạng, ví dụ 2025-12-31 09:00 hoặc 31/12/2025 09:00."),
            Issue::EndBad => t("Thời gian kết thúc chưa đúng dạng."),
            Issue::EndBeforeStart => t("Kết thúc trước khi bắt đầu: phần kết thúc bị bỏ qua."),
        }
    }
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn wifi_issues(w: &Wifi) -> Vec<Issue> {
    let mut v = Vec::new();
    if w.ssid.is_empty() {
        return v;
    }
    if w.ssid.len() > 32 {
        v.push(Issue::SsidTooLong);
    }
    let pw = &w.password;
    let n = pw.chars().count();
    match w.sec {
        WifiSec::Open => {}
        _ if pw.is_empty() => v.push(Issue::NoPassword),
        WifiSec::Wpa if n < 8 => v.push(Issue::WpaTooShort),
        WifiSec::Wpa if n > 63 && !(n == 64 && is_hex(pw)) => v.push(Issue::WpaTooLong),
        WifiSec::Wep if !(matches!(n, 5 | 13) || (matches!(n, 10 | 26) && is_hex(pw))) => v.push(Issue::WepLength),
        _ => {}
    }
    v
}

/// One address: a local part, one @, a dotted domain, no spaces.
fn looks_like_email(s: &str) -> bool {
    let s = s.trim();
    let Some((local, domain)) = s.split_once('@') else { return false };
    !local.is_empty() && !domain.contains('@') && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !domain.contains("..") && !s.contains(char::is_whitespace)
}

/// A phone number has digits and nothing a dialler would drop but spaces, dots, dashes and brackets.
fn phone_ok(s: &str) -> bool {
    let s = s.trim();
    s.chars().all(|c| c.is_ascii_digit() || " +*#-.()".contains(c)) && s.chars().filter(|c| c.is_ascii_digit()).count() >= 3
}

fn contact_issues(c: &Contact) -> Vec<Issue> {
    let mut v = Vec::new();
    if !c.email.trim().is_empty() && !looks_like_email(&c.email) {
        v.push(Issue::EmailBad);
    }
    if !c.phone.trim().is_empty() && !phone_ok(&c.phone) {
        v.push(Issue::PhoneBad);
    }
    let url = c.url.trim();
    if !url.is_empty() && !url.contains("://") {
        v.push(Issue::UrlNoScheme);
    }
    v
}

fn email_issues(e: &Email) -> Vec<Issue> {
    let to = e.to.trim();
    if !to.is_empty() && !to.split(',').all(looks_like_email) {
        return vec![Issue::EmailBad];
    }
    Vec::new()
}

fn phone_issues(p: &Phone) -> Vec<Issue> {
    if !p.number.trim().is_empty() && !phone_ok(&p.number) {
        return vec![Issue::PhoneBad];
    }
    Vec::new()
}

fn event_issues(e: &Event) -> Vec<Issue> {
    let mut v = Vec::new();
    let start = parse_when(&e.start, e.all_day);
    if e.title.trim().is_empty() && (start.is_some() || !e.location.trim().is_empty()) {
        v.push(Issue::TitleEmpty);
    }
    if !e.start.trim().is_empty() && start.is_none() {
        v.push(Issue::StartBad);
    }
    if !e.end.trim().is_empty() {
        match (start, parse_when(&e.end, e.all_day)) {
            (_, None) => v.push(Issue::EndBad),
            (Some(s), Some(end)) if end < s => v.push(Issue::EndBeforeStart),
            _ => {}
        }
    }
    v
}

// --- History of generated codes -----------------------------------------------------------

/// The most codes the history keeps.
const HISTORY_MAX: usize = 30;

/// A code that was copied or saved: what it holds (Wi-Fi passwords taken out), when, and its level.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
struct HistoryItem {
    kind: Preset,
    payload: String,
    ecl: Ecl,
    /// Seconds since 1970 (UTC).
    at: i64,
}

/// The WIFI: text without its password (the history never keeps one).
fn redact_wifi(payload: &str) -> String {
    let Some(body) = payload.strip_prefix("WIFI:") else { return payload.to_string() };
    let mut out = String::from("WIFI:");
    for field in wifi_fields(body) {
        // Other makers may write "p:" or a space before it: that is a password all the same.
        let password = field.trim_start().get(..2).is_some_and(|k| k.eq_ignore_ascii_case("P:"));
        if !password && !field.is_empty() {
            out.push_str(&field);
            out.push(';');
        }
    }
    out.push(';');
    out
}

/// The `K:value` fields of a WIFI: body, still escaped, split at unescaped `;`.
fn wifi_fields(body: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut esc = false;
    for c in body.chars() {
        if esc {
            cur.push(c);
            esc = false;
        } else if c == '\\' {
            cur.push(c);
            esc = true;
        } else if c == ';' {
            fields.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        fields.push(cur);
    }
    fields
}

fn wifi_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut esc = false;
    for c in s.chars() {
        if !esc && c == '\\' {
            esc = true;
        } else {
            out.push(c);
            esc = false;
        }
    }
    out
}

/// The Wi-Fi form of a WIFI: text (the password stays empty).
fn wifi_from_payload(payload: &str) -> Option<Wifi> {
    let body = payload.get(..5).filter(|h| h.eq_ignore_ascii_case("WIFI:")).map(|_| &payload[5..])?;
    let mut w = Wifi::default();
    for f in wifi_fields(body) {
        if let Some(v) = f.strip_prefix("S:") {
            w.ssid = wifi_unescape(v);
        } else if let Some(v) = f.strip_prefix("T:") {
            w.sec = match v.to_ascii_uppercase().as_str() {
                "WEP" => WifiSec::Wep,
                "NOPASS" | "" => WifiSec::Open,
                _ => WifiSec::Wpa,
            };
        } else if f.eq_ignore_ascii_case("H:true") {
            w.hidden = true;
        }
    }
    (!w.ssid.is_empty()).then_some(w)
}

/// What of a payload may be written to the history file, whatever form made it: a Wi-Fi code
/// (also one scanned and used as text) loses its password, and a one-time-password secret
/// (otpauth://) is never kept. None: do not store it.
fn history_safe(payload: &str) -> Option<String> {
    let head: String = payload.trim_start().chars().take(20).collect::<String>().to_ascii_lowercase();
    if head.starts_with("otpauth:") || head.starts_with("otpauth-migration:") {
        return None;
    }
    if head.starts_with("wifi:") {
        let body = &payload.trim_start()[5..];
        return Some(redact_wifi(&format!("WIFI:{body}")));
    }
    Some(payload.to_string())
}

/// Adds a code to the top of the history: the same content moves up instead of repeating, and
/// the oldest drop off past HISTORY_MAX.
fn push_history(list: &mut Vec<HistoryItem>, kind: Preset, payload: &str, ecl: Ecl, at: i64) {
    let Some(payload) = history_safe(payload) else { return };
    if payload.is_empty() {
        return;
    }
    list.retain(|h| h.payload != payload);
    list.insert(0, HistoryItem { kind, payload, ecl, at });
    list.truncate(HISTORY_MAX);
}

/// A one-line name for a history entry.
fn history_title(h: &HistoryItem) -> String {
    let field = |key: &str| h.payload.split("\r\n").find_map(|l| l.strip_prefix(key)).map(|s| s.replace("\\,", ",").replace("\\;", ";").replace("\\n", " ").replace("\\\\", "\\"));
    let s = match h.kind {
        Preset::Wifi => wifi_from_payload(&h.payload).map(|w| format!("Wi-Fi · {}", w.ssid)),
        Preset::Contact => field("FN:"),
        // An all-day event has DTSTART;VALUE=DATE: instead of DTSTART:.
        Preset::Event => field("SUMMARY:").or_else(|| field("DTSTART:")).or_else(|| field("DTSTART;VALUE=DATE:")),
        Preset::Email => h.payload.strip_prefix("mailto:").map(|s| s.split('?').next().unwrap_or("").to_string()).filter(|s| !s.is_empty()),
        Preset::Phone => h.payload.strip_prefix("tel:").or_else(|| h.payload.strip_prefix("SMSTO:")).map(|s| s.split(':').next().unwrap_or("").to_string()),
        Preset::Text | Preset::Batch => None,
    };
    let s = s.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| h.payload.lines().next().unwrap_or("").to_string());
    let s = s.trim();
    if s.chars().count() > 80 {
        s.chars().take(80).chain("…".chars()).collect()
    } else {
        s.to_string()
    }
}

/// The file name offered when a code is saved, from what it holds ("qr-example-com-menu.png"),
/// or "qr.<ext>". Secrets never reach a file name: Wi-Fi passwords are taken out first and a
/// one-time-password code is just "qr".
fn export_name(kind: Preset, payload: &str, ext: &str) -> String {
    let s = history_safe(payload).map(|p| slug(&history_title(&HistoryItem { kind, payload: p, ecl: Ecl::M, at: 0 }), 40)).unwrap_or_default();
    if s.is_empty() {
        format!("qr.{ext}")
    } else {
        format!("qr-{s}.{ext}")
    }
}

fn history_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-qr-history.json")
}

// Settings are read with `theme::load_or_keep`: a file that cannot be read or parsed is kept (a
// `.bad-<ms>` copy is made of a broken one), is never written in this run, and its problem is
// shown once as a toast.
static LOAD_PROBLEMS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Loads `path` with [`crate::theme::load_or_keep`]; `keep` is set while the file must not be
/// written. No copy is made in tests or screenshot runs.
fn load_kept<T: serde::de::DeserializeOwned + Default>(path: &std::path::Path, keep: &std::sync::atomic::AtomicBool) -> T {
    let k = crate::theme::load_or_keep::<T>(path, !cfg!(test) && std::env::var_os("DEVSUITE_NATIVE_SHOT").is_none());
    keep.store(k.blocked, std::sync::atomic::Ordering::Relaxed);
    if let Some(m) = k.problem {
        LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()).push(m);
    }
    k.value
}

/// Shows (once) what went wrong loading the settings.
fn show_load_problems(ctx: &egui::Context) {
    let list = std::mem::take(&mut *LOAD_PROBLEMS.lock().unwrap_or_else(|e| e.into_inner()));
    for m in list {
        kit::toast(ctx, kit::Kind::Error, m);
    }
}

fn load_history() -> Vec<HistoryItem> {
    if shot_on_user_data() {
        return Vec::new();
    }
    let v: Vec<HistoryItem> = load_kept(&history_path(), &KEEP_HISTORY);
    // Entries written by older versions lose their secrets too (the file is rewritten on the
    // next change).
    let mut v: Vec<HistoryItem> = v.into_iter().filter_map(|mut h| history_safe(&h.payload).map(|p| { h.payload = p; h })).collect();
    v.truncate(HISTORY_MAX);
    v
}

/// Set while native-tb-qr-history.json could not be read or parsed: it is not written in this run.
static KEEP_HISTORY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The same for the settings file.
static KEEP_SETTINGS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn save_history(list: &[HistoryItem]) {
    // A screenshot run never writes the user's data.
    if shot() || KEEP_HISTORY.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Ok(json) = serde_json::to_string_pretty(list) {
        let _ = crate::theme::write_atomic(&history_path(), &json);
    }
}

// ---------------------------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------------------------

/// The largest exported image side, in pixels.
const MAX_EXPORT_PX: usize = 8192;
/// The largest image put on the clipboard.
const MAX_CLIP_PX: usize = 4096;

/// A square RGB picture `side` pixels wide as PNG file bytes (encoded in memory, so the file
/// itself is written in one go).
fn png_bytes(side: usize, rgb: Vec<u8>) -> Result<Vec<u8>, String> {
    let img = image::RgbImage::from_raw(side as u32, side as u32, rgb).ok_or_else(|| t("Không tạo được ảnh").to_string())?;
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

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
fn render_svg(code: &QrCode, margin: usize, module_px: usize, fg: [u8; 3], bg: [u8; 3], logo: Option<(&str, u32)>) -> String {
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
    let extra = match logo {
        Some((uri, pct)) => {
            let (start, cleared, inner) = logo_box(code.size, margin, pct);
            let off = start as f32 + (cleared - inner) as f32 / 2.0;
            format!(
                "<rect x=\"{start}\" y=\"{start}\" width=\"{cleared}\" height=\"{cleared}\" fill=\"{}\"/>\n<image x=\"{off}\" y=\"{off}\" width=\"{inner}\" height=\"{inner}\" preserveAspectRatio=\"xMidYMid meet\" href=\"{uri}\"/>\n",
                hex(bg)
            )
        }
        None => String::new(),
    };
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {total} {total}\" width=\"{px}\" height=\"{px}\" shape-rendering=\"crispEdges\">\n<rect width=\"{total}\" height=\"{total}\" fill=\"{}\"/>\n<path fill=\"{}\" d=\"{d}\"/>\n{extra}</svg>\n",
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

// --- The logo -----------------------------------------------------------------------------

/// The logo's width in percent of the code's width.
const LOGO_MIN: u32 = 10;
const LOGO_MAX: u32 = 30;

/// The square cleared for a logo, in modules from the image's top-left (quiet zone included):
/// (start, side of the cleared square, side of the logo inside it). The logo is centred on the
/// module grid with one module of background around it.
fn logo_box(code_size: usize, margin: usize, pct: u32) -> (usize, usize, usize) {
    let mut inner = ((code_size as f32 * pct.clamp(LOGO_MIN, LOGO_MAX) as f32 / 100.0).round() as usize).max(3);
    if (code_size - inner) % 2 == 1 {
        inner += 1;
    }
    let cleared = (inner + 2).min(code_size);
    (margin + (code_size - cleared) / 2, cleared, inner.min(cleared))
}

/// The share of the code's modules the cleared square covers.
fn logo_coverage(code_size: usize, pct: u32) -> f32 {
    let (_, cleared, _) = logo_box(code_size, 0, pct);
    (cleared * cleared) as f32 / (code_size * code_size) as f32
}

/// Paints the logo over RGB pixels: the cleared square in the background colour, then the logo
/// fitted inside it (aspect kept) and blended by its alpha.
fn overlay_logo(rgb: &mut [u8], side: usize, scale: usize, code_size: usize, margin: usize, pct: u32, bg: [u8; 3], logo: &image::RgbaImage) {
    let (start, cleared, inner) = logo_box(code_size, margin, pct);
    let (x0, s) = (start * scale, cleared * scale);
    for y in x0..(x0 + s).min(side) {
        for x in x0..(x0 + s).min(side) {
            rgb[(y * side + x) * 3..(y * side + x) * 3 + 3].copy_from_slice(&bg);
        }
    }
    let box_px = inner * scale;
    let (lw, lh) = (logo.width().max(1) as f32, logo.height().max(1) as f32);
    let k = (box_px as f32 / lw).min(box_px as f32 / lh);
    let (w, h) = (((lw * k).round() as u32).max(1), ((lh * k).round() as u32).max(1));
    let fitted = image::imageops::resize(logo, w, h, image::imageops::FilterType::Lanczos3);
    let ox = x0 + (s - w as usize) / 2;
    let oy = x0 + (s - h as usize) / 2;
    for (lx, ly, px) in fitted.enumerate_pixels() {
        let (x, y) = (ox + lx as usize, oy + ly as usize);
        if x >= side || y >= side {
            continue;
        }
        let a = px.0[3] as u32;
        let i = (y * side + x) * 3;
        for c in 0..3 {
            rgb[i + c] = ((px.0[c] as u32 * a + rgb[i + c] as u32 * (255 - a) + 127) / 255) as u8;
        }
    }
}

/// The code as RGB pixels with the logo, if any.
fn render_final(code: &QrCode, margin: usize, scale: usize, fg: [u8; 3], bg: [u8; 3], logo: Option<(&image::RgbaImage, u32)>) -> (usize, Vec<u8>) {
    let (side, mut rgb) = render_rgb(code, margin, scale, fg, bg);
    if let Some((img, pct)) = logo {
        overlay_logo(&mut rgb, side, scale, code.size, margin, pct, bg, img);
    }
    (side, rgb)
}

/// The logo as a PNG data URI (embedded in exported SVGs).
fn logo_data_uri(img: &image::RgbaImage) -> Option<String> {
    use base64::Engine as _;
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone()).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(out)))
}

/// Renders the code and reads it back with the scanner: whether a phone has a fair chance.
fn verify(code: &QrCode, margin: usize, fg: [u8; 3], bg: [u8; 3], logo: Option<(&image::RgbaImage, u32)>, payload: &str) -> bool {
    let scale = export_scale(code.size, margin.max(2), 4, 900);
    let (side, rgb) = render_final(code, margin.max(2), scale, fg, bg, logo);
    let gray: Vec<u8> = rgb.chunks(3).map(|c| ((c[0] as u32 * 299 + c[1] as u32 * 587 + c[2] as u32 * 114) / 1000) as u8).collect();
    scan::scan_gray(&gray, side, side).is_ok_and(|r| r.0 == payload.as_bytes())
}

// --- Batch --------------------------------------------------------------------------------

/// The lines that become codes: trimmed, blank lines skipped.
fn batch_lines(text: &str) -> Vec<&str> {
    text.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect()
}

/// A short file-name-safe form of a line ("https://a.com/x y" → "a-com-x-y").
fn slug(s: &str, max: usize) -> String {
    let s = s.trim();
    let s = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")).unwrap_or(s);
    let mut out = String::new();
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.chars().count() >= max {
            break;
        }
    }
    out.trim_end_matches('-').to_string()
}

/// The file stem of line `i` (0-based) of `total`: "qr-007", or "007-example-com" with names.
fn batch_stem(i: usize, total: usize, line: &str, named: bool) -> String {
    let width = total.max(1).to_string().len().max(3);
    let n = format!("{:0width$}", i + 1);
    // A Wi-Fi password or a one-time-password secret in the list never reaches a file name.
    // Behind other text (a table row kept whole) it cannot be cut out: the number alone.
    let low = line.to_ascii_lowercase();
    let inside = ["wifi:", "otpauth:", "otpauth-migration:"].iter().any(|k| low.rfind(k).is_some_and(|at| at > 0));
    let s = if named && !inside { history_safe(line).map(|l| slug(&l, 40)).unwrap_or_default() } else { String::new() };
    if s.is_empty() {
        format!("qr-{n}")
    } else {
        format!("{n}-{s}")
    }
}

/// A batch line split into its file name and its content: two columns pasted from a spreadsheet
/// ("name<Tab>content") name the file; a line without a tab, or with an empty side, is content only.
fn batch_entry(line: &str) -> (Option<&str>, &str) {
    match line.split_once('\t') {
        Some((name, content)) if !name.trim().is_empty() && !content.trim().is_empty() => (Some(name.trim()), content.trim()),
        _ => (None, line.trim()),
    }
}

/// A file stem made from a name the user typed: characters Windows refuses become "-", trailing
/// dots and spaces go, it is cut to 80 characters, and the reserved device names get a "-" after
/// them. Empty when nothing usable is left.
fn safe_stem(name: &str) -> String {
    let mut s: String = name.trim().chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).take(80).collect();
    while s.ends_with('.') || s.ends_with(' ') {
        s.pop();
    }
    let s = s.trim_start().to_string();
    if !s.chars().any(char::is_alphanumeric) {
        return String::new();
    }
    let base = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || ((base.starts_with("COM") || base.starts_with("LPT")) && base.len() == 4 && base.as_bytes()[3].is_ascii_digit());
    if reserved {
        format!("{s}-")
    } else {
        s
    }
}

/// The file stem of batch line `i`: the line's own name column when it has one, else
/// [`batch_stem`] of its content.
fn entry_stem(i: usize, total: usize, line: &str, named: bool) -> String {
    let (name, content) = batch_entry(line);
    match name.map(safe_stem).filter(|s| !s.is_empty()) {
        Some(s) => s,
        None => batch_stem(i, total, content, named),
    }
}

/// The largest text file read into the batch list (tens of thousands of lines; more would make
/// the text box slow to draw).
const BATCH_FILE_MAX: u64 = 1 << 20;

/// The lines of a text file for the batch list (a UTF-8 BOM dropped, CRLF kept as lines). Excel's
/// "Unicode Text" is UTF-16: read as UTF-8 it became a list of broken characters.
fn batch_file_text(bytes: &[u8]) -> String {
    let wide = |b: &[u8], unit: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect::<Vec<_>>());
    match bytes {
        [0xFF, 0xFE, rest @ ..] => return wide(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => return wide(rest, u16::from_be_bytes),
        _ => {}
    }
    let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8_lossy(b).into_owned()
}

/// A CSV file as batch lines. A row of two cells is "name<Tab>content", as pasted from a
/// spreadsheet; one cell is content. Quotes are taken off (a line break inside them becomes a
/// space), and Excel's ";" separator is understood. Rows of more cells, and those starting with
/// a link (a comma inside a URL), stay whole.
fn csv_batch_text(text: &str) -> String {
    let head = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let sep = if head.matches(';').count() > head.matches(',').count() { ';' } else { ',' };
    let mut rows: Vec<Vec<String>> = vec![vec![String::new()]];
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let row = rows.last_mut().unwrap();
        let cell = row.last_mut().unwrap();
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            // A quote opens a cell only at its start; inside a word it is a plain character.
            '"' if cell.trim().is_empty() => {
                cell.clear();
                quoted = true;
            }
            '\r' => {}
            '\n' if !quoted => rows.push(vec![String::new()]),
            '\n' | '\t' => cell.push(' '),
            c if c == sep && !quoted => row.push(String::new()),
            c => cell.push(c),
        }
    }
    let mut out = String::new();
    for row in &rows {
        let used = row.iter().rposition(|c| !c.trim().is_empty()).map_or(0, |i| i + 1);
        match &row[..used] {
            [] => continue,
            [name, content] if !name.contains("://") => out.push_str(&format!("{}\t{}", name.trim(), content.trim())),
            cells => out.push_str(cells.join(&sep.to_string()).trim()),
        }
        out.push('\n');
    }
    out
}

/// `dir/stem.ext`, or `dir/stem-2.ext` … when that name is taken: files are never overwritten.
fn unique_path(dir: &std::path::Path, stem: &str, ext: &str, exists: impl Fn(&std::path::Path) -> bool) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !exists(&first) {
        return first;
    }
    (2..).map(|k| dir.join(format!("{stem}-{k}.{ext}"))).find(|p| !exists(p)).unwrap()
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

/// What the page keeps between runs (native-tb-qr.json): the look, never the form's content. The
/// codes that were copied or saved go to their own history file (native-tb-qr-history.json, can be
/// turned off), with Wi-Fi passwords taken out.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    preset: Preset,
    ecl: Ecl,
    module_px: u32,
    margin: u32,
    fg: [u8; 3],
    bg: [u8; 3],
    /// The logo's width, in percent of the code's.
    logo_pct: u32,
    /// Batch: SVG files instead of PNG.
    batch_svg: bool,
    /// Batch: file names from the line's text instead of numbers only.
    batch_named: bool,
    /// Codes that are copied or saved go into the history.
    history: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { preset: Preset::Text, ecl: Ecl::M, module_px: 10, margin: 4, fg: [0, 0, 0], bg: [255, 255, 255], logo_pct: 20, batch_svg: false, batch_named: true, history: true }
    }
}

impl Settings {
    fn sane(mut self) -> Self {
        self.module_px = self.module_px.clamp(1, 40);
        self.margin = self.margin.min(16);
        self.logo_pct = self.logo_pct.clamp(LOGO_MIN, LOGO_MAX);
        self
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-qr.json")
}

fn shot() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// A screenshot run that could read the user's own files: those are never shown. One with its own
/// data folder loads what is in it.
fn shot_on_user_data() -> bool {
    shot() && std::env::var_os("DEVSUITE_NATIVE_DATA_DIR").is_none()
}

fn load_settings() -> Settings {
    if shot_on_user_data() {
        return Settings::default();
    }
    load_kept::<Settings>(&saved_path(), &KEEP_SETTINGS).sane()
}

fn save_settings(s: &Settings) {
    // A screenshot run never writes the user's settings.
    if shot() || KEEP_SETTINGS.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if let Ok(json) = serde_json::to_string_pretty(s) {
        let _ = crate::theme::write_atomic(&saved_path(), &json);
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
    event: Event,
    /// Codes copied or saved, newest first (at most HISTORY_MAX).
    history: Vec<HistoryItem>,
    history_filter: String,
    /// Clearing the history waits for a yes.
    confirm_clear: bool,
    /// The last encode: its payload, level and result.
    cache: Option<(String, Ecl, Encoded)>,
    /// A PNG being written on a worker thread.
    saving: Option<Receiver<Result<PathBuf, String>>>,
    /// Batch: one line per code.
    batch_text: String,
    /// The line of the batch list whose code is shown (from 0).
    batch_at: usize,
    batch: Option<BatchJob>,
    /// The logo drawn in the middle of the code (kept in memory only).
    logo: Option<Logo>,
    logo_rx: Option<Receiver<Result<(String, image::RgbaImage), String>>>,
    logo_seq: u64,
    /// A picture being scanned, and the last scan: (file name, text or error).
    scan_rx: Option<Receiver<(String, Result<String, ScanErr>)>>,
    scanned: Option<(String, Result<String, ScanErr>)>,
    /// The read-back check of the current code: its key, and the answer when known.
    check: Option<(u64, Option<bool>)>,
    check_rx: Option<Receiver<(u64, bool)>>,
    /// The picture for the clipboard, rendered on a worker thread (up to 4096 px a side).
    copy_rx: Option<Receiver<egui::ColorImage>>,
    /// When the look last changed and is not saved yet (saved ~0.6 s later, not every frame of a
    /// slider drag).
    dirty: Option<std::time::Instant>,
}

impl Drop for State {
    fn drop(&mut self) {
        // A change made just before the page went away is not lost.
        if self.dirty.is_some() {
            save_settings(&self.s);
        }
    }
}

/// Why a scan gave no text: the picture could not be opened, or no code was read in it.
#[derive(Clone, Debug, PartialEq)]
enum ScanErr {
    Open(String),
    NoCode(String),
}

/// Reads and decodes a picture file (size and memory limits, readable errors).
fn load_picture(path: &std::path::Path) -> Result<image::DynamicImage, String> {
    crate::tb_image::read_image_file(path).and_then(|b| crate::tb_image::decode_image(&b))
}

/// Reads a picture file to scan: like `load_picture`, and an SVG or SVGZ is drawn on white.
fn load_scan_picture(path: &std::path::Path) -> Result<image::DynamicImage, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    crate::tb_image::read_image_file(path).and_then(|b| crate::tb_image::decode_picture(&b, &name))
}

/// The password of a WIFI: text, unescaped (None when it has none).
fn wifi_password(payload: &str) -> Option<String> {
    let body = payload.get(..5).filter(|h| h.eq_ignore_ascii_case("WIFI:")).map(|_| &payload[5..])?;
    wifi_fields(body).iter().find_map(|f| f.strip_prefix("P:").map(wifi_unescape)).filter(|p| !p.is_empty())
}

struct Logo {
    name: String,
    img: Arc<image::RgbaImage>,
    tex: egui::TextureHandle,
    id: u64,
}

/// A batch export on a worker thread.
struct BatchJob {
    total: usize,
    done: Arc<std::sync::atomic::AtomicUsize>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    /// (files written, folder, errors) when finished.
    rx: Receiver<(usize, PathBuf, Vec<String>)>,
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
            event: Event::default(),
            history: Vec::new(),
            history_filter: String::new(),
            confirm_clear: false,
            cache: None,
            saving: None,
            batch_text: String::new(),
            batch_at: 0,
            batch: None,
            logo: None,
            logo_rx: None,
            logo_seq: 0,
            scan_rx: None,
            scanned: None,
            check: None,
            check_rx: None,
            copy_rx: None,
            dirty: None,
        }
    }
}

/// The form's width when the page is wide enough for two columns, the code at the right. From
/// 596 px on (a 900 px window): in one column a code sat under its form, below the fold, while the
/// form still needs ~300 px for its widest switch.
fn form_width(page: f32) -> Option<f32> {
    match page {
        w if w >= 740.0 => Some((w * 0.44).clamp(320.0, 480.0)),
        w if w >= 596.0 => Some((w - 270.0).min(326.0)),
        _ => None,
    }
}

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
            Preset::Event => event_payload(&self.event),
            Preset::Batch => {
                let lines = batch_lines(&self.batch_text);
                lines.get(self.batch_at).or(lines.last()).map(|l| batch_entry(l).1.to_string()).unwrap_or_default()
            }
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
            self.history = load_history();
            show_load_problems(ui.ctx());
            if shot() {
                self.shot_content(ui.ctx());
            }
        }
        self.poll_saving(ui.ctx());
        self.poll_jobs(ui.ctx());
        self.input(ui.ctx());
        let (payload, enc) = self.current();
        let code = enc.as_ref().and_then(|r| r.as_ref().ok().cloned());
        if let Some(c) = &code {
            self.run_check(ui.ctx(), c, &payload);
            // Ctrl+S saves the PNG, in a text box too: that is where the code was just typed.
            // Ctrl+Shift+C copies the picture outside text boxes. A question on screen holds both.
            let ctx = ui.ctx().clone();
            if !self.confirm_clear {
                let typing = ctx.egui_wants_keyboard_input();
                let (save, copy) = ctx.input_mut(|i| (i.consume_key(egui::Modifiers::COMMAND, egui::Key::S), !typing && i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::C)));
                if save && self.save_png(&ctx, c, &payload) {
                    self.remember(&payload);
                }
                if copy {
                    self.copy_image(&ctx, c);
                    self.remember(&payload);
                }
            }
        }

        // No gap between the bar, the line under it and the two columns.
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
        self.toolbar(ui, p, &payload, code.as_deref());
        ui.spacing_mut().item_spacing.y = gap;

        let avail = ui.available_rect_before_wrap();
        if let Some(left_w) = form_width(avail.width()) {
            let left = egui::Rect::from_min_size(avail.min, Vec2::new(left_w, avail.height()));
            let right = egui::Rect::from_min_max(egui::pos2(left.right() + 1.0, avail.top()), avail.max);
            ui.painter().vline(left.right() + 0.5, avail.y_range(), Stroke::new(1.0, p.border));
            ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| {
                egui::ScrollArea::vertical().id_salt("tb-qr-form").auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(14, 12)).show(ui, |ui| {
                        self.form(ui, p, &payload);
                        self.look_form(ui, p);
                    });
                });
            });
            ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| {
                // Scrolls in a short window instead of cutting off the rows under the code.
                ui.painter().rect_filled(right, 0.0, p.bg2);
                let h = (right.height() - 28.0).max(0.0);
                egui::ScrollArea::vertical().id_salt("tb-qr-preview").auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin::same(14)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.preview(ui, p, enc.as_ref(), h);
                    });
                });
            });
            ui.allocate_rect(avail, egui::Sense::hover());
        } else {
            egui::ScrollArea::vertical().id_salt("tb-qr-narrow").auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 10)).show(ui, |ui| {
                    // What to type comes first: an empty preview filled the window and hid the box.
                    self.form(ui, p, &payload);
                    ui.add_space(12.0);
                    let h = if matches!(enc, Some(Ok(_))) { ui.available_width().clamp(220.0, 380.0) + 90.0 } else { 200.0 };
                    egui::Frame::new().fill(p.bg2).corner_radius(10).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.preview(ui, p, enc.as_ref(), h);
                    });
                    self.look_form(ui, p);
                });
            });
        }

        // Files dragged over the page: say what a drop does (the first picture is scanned).
        if ui.ctx().input(|i| !i.raw.hovered_files.is_empty()) {
            let painter = ui.painter_at(avail);
            painter.rect(avail.shrink(2.0), 10.0, kit::accent_bg(p), Stroke::new(2.0, p.accent), egui::StrokeKind::Inside);
            painter.text(avail.center(), egui::Align2::CENTER_CENTER, if self.s.preset == Preset::Batch { t("Thả file .txt, .csv, .tsv để thêm vào danh sách, hoặc ảnh để quét mã QR") } else { t("Thả ảnh để quét mã QR") }, egui::FontId::proportional(16.0), p.accent);
        }
        self.clear_modal(ui.ctx(), p);
        if self.s != self.saved {
            self.saved = self.s.clone();
            self.dirty = Some(std::time::Instant::now());
        }
        if let Some(at) = self.dirty {
            let wait = std::time::Duration::from_millis(600);
            if at.elapsed() >= wait {
                self.dirty = None;
                save_settings(&self.s);
            } else {
                ui.ctx().request_repaint_after(wait - at.elapsed());
            }
        }
    }

    /// Screenshot runs: DEVSUITE_NATIVE_QR_TAB picks the form (Text, Wifi, Contact, …) and
    /// DEVSUITE_NATIVE_QR_TEXT fills its main box, so the page can be seen with a code on it.
    /// DEVSUITE_NATIVE_QR_SCAN scans a picture file, DEVSUITE_NATIVE_QR_LOGO puts one in the middle
    /// and DEVSUITE_NATIVE_QR_ASK=1 shows the question before the history is emptied.
    fn shot_content(&mut self, ctx: &egui::Context) {
        if let Some(path) = std::env::var_os("DEVSUITE_NATIVE_QR_SCAN").map(PathBuf::from) {
            self.scan_with(ctx, path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), move || load_scan_picture(&path));
        }
        if let Some(path) = std::env::var_os("DEVSUITE_NATIVE_QR_LOGO").map(PathBuf::from) {
            self.open_logo(ctx, path);
        }
        self.confirm_clear = std::env::var_os("DEVSUITE_NATIVE_QR_ASK").is_some();
        if let Some(v) = std::env::var("DEVSUITE_NATIVE_QR_TAB").ok().and_then(|s| serde_json::from_value(serde_json::Value::String(s)).ok()) {
            self.s.preset = v;
        }
        let Ok(text) = std::env::var("DEVSUITE_NATIVE_QR_TEXT") else { return };
        match self.s.preset {
            Preset::Text => self.text = text,
            Preset::Wifi => self.wifi.ssid = text,
            Preset::Contact => self.contact.given = text,
            Preset::Email => self.email.to = text,
            Preset::Phone => self.phone.number = text,
            Preset::Event => self.event.start = text,
            Preset::Batch => self.batch_text = text.replace("\\n", "\n"),
        }
    }

    /// Asks before emptying the history.
    fn clear_modal(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.confirm_clear {
            return;
        }
        let mut answer = None;
        egui::Modal::new(egui::Id::NULL.with("tb-qr-clear-history"))
            .frame(egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18))
            .show(ctx, |ui| {
                ui.set_max_width(400.0);
                ui.label(RichText::new(t("Xoá lịch sử mã QR?")).size(15.0).strong().color(p.fg));
                ui.add_space(6.0);
                ui.label(RichText::new(tf(format!("{} mã sẽ bị xoá. Không thể hoàn tác.", self.history.len()))).color(p.fg2));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if kit::danger_btn(ui, p, "trash", t("Xoá")).clicked() {
                        answer = Some(true);
                    }
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        answer = Some(false);
                    }
                });
            });
        match answer {
            Some(true) => {
                self.history.clear();
                self.history_filter.clear();
                save_history(&self.history);
                self.confirm_clear = false;
            }
            Some(false) => self.confirm_clear = false,
            None => {}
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

    /// The logo and its size, for rendering.
    fn logo_ref(&self) -> Option<(Arc<image::RgbaImage>, u32)> {
        self.logo.as_ref().map(|l| (l.img.clone(), self.s.logo_pct))
    }

    /// The logo picker, the scanner, the read-back check and the batch export report here.
    fn poll_jobs(&mut self, ctx: &egui::Context) {
        use std::sync::mpsc::TryRecvError;
        let mut busy = false;
        if let Some(rx) = &self.logo_rx {
            match rx.try_recv() {
                Ok(Ok((name, img))) => {
                    self.logo_rx = None;
                    self.logo_seq += 1;
                    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], img.as_raw());
                    let tex = ctx.load_texture("tb-qr-logo", ci, egui::TextureOptions::LINEAR);
                    self.logo = Some(Logo { name, img: Arc::new(img), tex, id: self.logo_seq });
                    // A logo hides modules: the highest level gives the most room.
                    if self.s.ecl != Ecl::H {
                        self.s.ecl = Ecl::H;
                        kit::toast(ctx, kit::Kind::Info, t("Đã chuyển sang mức sửa lỗi H để mã vẫn quét được khi có logo"));
                    }
                }
                Ok(Err(e)) => {
                    self.logo_rx = None;
                    kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được logo: {e}")));
                }
                Err(TryRecvError::Empty) => busy = true,
                Err(TryRecvError::Disconnected) => self.logo_rx = None,
            }
        }
        if let Some(rx) = &self.scan_rx {
            match rx.try_recv() {
                Ok(r) => {
                    self.scan_rx = None;
                    match &r.1 {
                        Ok(_) => kit::toast(ctx, kit::Kind::Ok, t("Đã đọc được mã QR")),
                        Err(ScanErr::Open(e)) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không mở được ảnh: {e}"))),
                        Err(ScanErr::NoCode(_)) => kit::toast(ctx, kit::Kind::Error, t("Không tìm thấy mã QR đọc được trong ảnh")),
                    }
                    self.scanned = Some(r);
                }
                Err(TryRecvError::Empty) => busy = true,
                Err(TryRecvError::Disconnected) => self.scan_rx = None,
            }
        }
        if let Some(rx) = &self.check_rx {
            match rx.try_recv() {
                Ok((key, ok)) => {
                    self.check_rx = None;
                    if let Some(c) = &mut self.check {
                        if c.0 == key {
                            c.1 = Some(ok);
                        }
                    }
                }
                Err(TryRecvError::Empty) => busy = true,
                Err(TryRecvError::Disconnected) => self.check_rx = None,
            }
        }
        if let Some(rx) = &self.copy_rx {
            match rx.try_recv() {
                Ok(img) => {
                    self.copy_rx = None;
                    let side = img.width();
                    ctx.copy_image(img);
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép ảnh {side}×{side} px")));
                }
                Err(TryRecvError::Empty) => busy = true,
                Err(TryRecvError::Disconnected) => {
                    self.copy_rx = None;
                    kit::toast(ctx, kit::Kind::Error, t("Không sao chép được ảnh"));
                }
            }
        }
        if let Some(job) = &self.batch {
            match job.rx.try_recv() {
                Ok((n, dir, errors)) => {
                    let cancelled = job.cancel.load(std::sync::atomic::Ordering::Relaxed);
                    self.batch = None;
                    if errors.is_empty() {
                        let msg = if cancelled { tf(format!("Đã dừng: đã lưu {n} mã vào {}", dir.display())) } else { tf(format!("Đã lưu {n} mã vào {}", dir.display())) };
                        kit::toast(ctx, kit::Kind::Ok, msg);
                    } else {
                        kit::toast(ctx, kit::Kind::Error, tf(format!("Đã lưu {n} mã, {} lỗi: {}", errors.len(), errors[0])));
                    }
                }
                Err(TryRecvError::Empty) => busy = true,
                Err(TryRecvError::Disconnected) => self.batch = None,
            }
        }
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }
    }

    /// Dropped or pasted pictures are scanned; Ctrl+O picks one.
    fn input(&mut self, ctx: &egui::Context) {
        let (dropped, pasted) = ctx.input(|i| {
            let img = i.events.iter().find_map(|e| match e {
                egui::Event::PasteImage(c) => Some(c.clone()),
                _ => None,
            });
            (i.raw.dropped_files.first().cloned().map(|f| (f, i.raw.dropped_files.len())), img)
        });
        // On the batch form a dropped list joins the lines (it was scanned as a broken picture).
        let list = |f: &std::path::Path| self.s.preset == Preset::Batch && f.extension().and_then(|e| e.to_str()).is_some_and(|e| ["txt", "csv", "tsv"].iter().any(|x| e.eq_ignore_ascii_case(x)));
        let is_list = dropped.as_ref().is_some_and(|(f, _)| list(f.path()));
        if let (true, Some((f, _))) = (is_list, &dropped) {
            if self.batch.is_some() {
                kit::toast(ctx, kit::Kind::Info, t("Đang lưu mã — đợi xong hoặc bấm Dừng"));
            } else {
                self.import_batch_path(ctx, f.path());
            }
        } else if let Some((f, count)) = dropped {
            if count > 1 {
                kit::toast(ctx, kit::Kind::Info, tf(format!("Đã thả {count} file: chỉ quét ảnh đầu tiên")));
            }
            let name = f.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let path = f.path().to_path_buf();
            let file = name.clone();
            self.scan_with(ctx, name, move || {
                // A huge file is refused before it is read.
                if let Some(e) = std::fs::metadata(&path).ok().and_then(|m| crate::tb_image::file_size_problem(m.len())) {
                    return Err(e);
                }
                let bytes = match f.bytes() {
                    Ok(b) => b,
                    Err(_) => crate::tb_image::read_image_file(&path)?,
                };
                crate::tb_image::decode_picture(&bytes, &file)
            });
        }
        if let Some(c) = pasted {
            self.scan_with(ctx, t("Ảnh dán").to_string(), move || {
                let mut buf = Vec::with_capacity(c.pixels().len() * 4);
                for px in c.pixels() {
                    buf.extend_from_slice(&px.to_srgba_unmultiplied());
                }
                image::RgbaImage::from_raw(c.width() as u32, c.height() as u32, buf).map(image::DynamicImage::ImageRgba8).ok_or_else(|| t("Ảnh dán không hợp lệ").to_string())
            });
        }
        if !self.confirm_clear && !ctx.egui_wants_keyboard_input() && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
            self.scan_dialog(ctx);
        }
    }

    fn scan_dialog(&mut self, ctx: &egui::Context) {
        if self.scan_rx.is_some() {
            return;
        }
        let Some(path) = rfd::FileDialog::new().set_title(t("Quét mã QR từ ảnh")).add_filter(t("Ảnh"), &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico", "svg", "svgz"]).pick_file() else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.scan_with(ctx, name, move || load_scan_picture(&path));
    }

    /// Decodes a picture and scans it on a worker thread.
    fn scan_with(&mut self, ctx: &egui::Context, name: String, load: impl FnOnce() -> Result<image::DynamicImage, String> + Send + 'static) {
        if self.scan_rx.is_some() {
            // A drop or paste during a scan is not lost without a word.
            kit::toast(ctx, kit::Kind::Info, t("Đang quét ảnh trước — thử lại sau giây lát"));
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match load() {
                Ok(img) => scan::scan_image(&img).map_err(ScanErr::NoCode),
                Err(e) => Err(ScanErr::Open(e)),
            }))
            .unwrap_or_else(|_| Err(ScanErr::Open(t("Lỗi khi đọc ảnh").into())));
            let _ = tx.send((name, r));
            ctx.request_repaint();
        });
        self.scan_rx = Some(rx);
    }

    fn pick_logo(&mut self, ctx: &egui::Context) {
        if self.logo_rx.is_some() {
            return;
        }
        let Some(path) = rfd::FileDialog::new().set_title(t("Chọn logo")).add_filter(t("Ảnh"), &["png", "jpg", "jpeg", "gif", "webp", "bmp", "ico"]).pick_file() else { return };
        self.open_logo(ctx, path);
    }

    /// Reads a logo picture on a worker thread; `poll_jobs` puts it on the code.
    fn open_logo(&mut self, ctx: &egui::Context, path: PathBuf) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                load_picture(&path).map(|img| {
                    // A logo never needs more than 512 px.
                    let img = if img.width().max(img.height()) > 512 { img.resize(512, 512, image::imageops::FilterType::Lanczos3) } else { img };
                    (name, img.to_rgba8())
                })
            }))
            .unwrap_or_else(|_| Err(t("Lỗi khi đọc ảnh").into()));
            let r = r.and_then(|(n, img)| if img.width() == 0 || img.height() == 0 { Err(t("Ảnh rỗng (0 điểm ảnh)").to_string()) } else { Ok((n, img)) });
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        self.logo_rx = Some(rx);
    }

    /// Starts the read-back check when the code or its look changed (one check at a time).
    fn run_check(&mut self, ctx: &egui::Context, code: &Arc<QrCode>, payload: &str) {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (payload, self.s.ecl.letter(), self.s.margin, self.s.fg, self.s.bg, self.s.logo_pct, self.logo.as_ref().map(|l| l.id)).hash(&mut h);
        let key = h.finish();
        if self.check.as_ref().is_some_and(|c| c.0 == key) {
            return;
        }
        if self.check_rx.is_some() {
            // Answer pending for an older look: ask again when it arrives.
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
            return;
        }
        self.check = Some((key, None));
        let (code, payload, margin, fg, bg, logo) = (code.clone(), payload.to_string(), self.s.margin as usize, self.s.fg, self.s.bg, self.logo_ref());
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| verify(&code, margin, fg, bg, logo.as_ref().map(|(i, p)| (&**i, *p)), &payload))).unwrap_or(false);
            let _ = tx.send((key, ok));
            ctx.request_repaint();
        });
        self.check_rx = Some(rx);
    }

    /// Writes one file per line into a folder the user picks, on a worker thread.
    fn start_batch(&mut self, ctx: &egui::Context) {
        if self.batch.is_some() {
            return;
        }
        let lines: Vec<String> = batch_lines(&self.batch_text).into_iter().map(String::from).collect();
        if lines.is_empty() {
            return;
        }
        let Some(dir) = rfd::FileDialog::new().set_title(t("Chọn thư mục lưu mã QR")).pick_folder() else { return };
        let total = lines.len();
        let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let (d2, c2, ctx2) = (done.clone(), cancel.clone(), ctx.clone());
        let (ecl, margin, px, fg, bg, svg, named, logo) = (self.s.ecl, self.s.margin as usize, self.s.module_px as usize, self.s.fg, self.s.bg, self.s.batch_svg, self.s.batch_named, self.logo_ref());
        std::thread::spawn(move || {
            let uri = if svg { logo.as_ref().and_then(|(i, _)| logo_data_uri(i)) } else { None };
            let mut errors = Vec::new();
            let mut written = 0;
            for (i, line) in lines.iter().enumerate() {
                if c2.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let stem = entry_stem(i, total, line, named);
                let r = qr::encode(batch_entry(line).1.as_bytes(), ecl).map_err(|_| tf(format!("dòng {} quá dài", i + 1))).and_then(|code| {
                    let path = unique_path(&dir, &stem, if svg { "svg" } else { "png" }, |p| p.exists());
                    if svg {
                        let text = render_svg(&code, margin, px, fg, bg, uri.as_deref().zip(logo.as_ref().map(|l| l.1)));
                        crate::tb_image::write_bytes_atomic(&path, text.as_bytes())
                    } else {
                        let scale = export_scale(code.size, margin, px, MAX_EXPORT_PX);
                        let (side, rgb) = render_final(&code, margin, scale, fg, bg, logo.as_ref().map(|(i, p)| (&**i, *p)));
                        png_bytes(side, rgb).and_then(|b| crate::tb_image::write_bytes_atomic(&path, &b))
                    }
                });
                match r {
                    Ok(()) => written += 1,
                    Err(e) => errors.push(e),
                }
                d2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                ctx2.request_repaint();
            }
            let _ = tx.send((written, dir, errors));
            ctx2.request_repaint();
        });
        self.batch = Some(BatchJob { total, done, cancel, rx });
    }

    /// Asks for a text file and adds its lines to the batch list.
    fn import_batch_file(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new().set_title(t("Nhập danh sách từ file")).add_filter(t("Văn bản"), &["txt", "csv", "tsv"]).add_filter(t("Tất cả file"), &["*"]).pick_file() else { return };
        self.import_batch_path(ctx, &path);
    }

    /// Adds the lines of a text file to the end of the batch list (what is typed
    /// already stays).
    fn import_batch_path(&mut self, ctx: &egui::Context, path: &std::path::Path) {
        let read = std::fs::metadata(path).map_err(|e| e.to_string()).and_then(|m| {
            if m.len() > BATCH_FILE_MAX {
                Err(tf(format!("File quá lớn ({}), tối đa {}", crate::tb_image::human_size(m.len()), crate::tb_image::human_size(BATCH_FILE_MAX))))
            } else {
                std::fs::read(path).map_err(|e| e.to_string())
            }
        });
        match read {
            Ok(bytes) => {
                let mut text = batch_file_text(&bytes);
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")) {
                    text = csv_batch_text(&text);
                }
                let n = batch_lines(&text).len();
                if n == 0 {
                    kit::toast(ctx, kit::Kind::Info, t("File không có dòng nào"));
                    return;
                }
                if !self.batch_text.is_empty() && !self.batch_text.ends_with('\n') {
                    self.batch_text.push('\n');
                }
                self.batch_text.push_str(&text);
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã thêm {n} dòng")));
            }
            Err(e) => kit::toast(ctx, kit::Kind::Error, tf(format!("Không đọc được file: {e}"))),
        }
    }

    /// The preset switch, and the copy and save buttons on the right.
    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, payload: &str, code: Option<&QrCode>) {
        kit::toolbar_frame(p).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                let room = ui.available_width();
                let items = [
                    (Preset::Text, t("Văn bản / URL")),
                    (Preset::Wifi, t("Wi-Fi")),
                    (Preset::Contact, t("Danh bạ")),
                    (Preset::Email, t("Email")),
                    (Preset::Phone, t("Điện thoại / SMS")),
                    (Preset::Event, t("Sự kiện")),
                    (Preset::Batch, t("Hàng loạt")),
                ];
                // Seven words do not fit a narrow window: the switch would run past the right edge.
                let font = egui::FontId::new(12.5, crate::theme::semibold());
                let need: f32 = items.iter().map(|i| ui.fonts_mut(|f| f.layout_no_wrap(i.1.to_string(), font.clone(), p.fg).size().x) + 22.0).sum::<f32>() + 6.0;
                let list = need > room;
                if list {
                    let cur = items.iter().find(|i| i.0 == self.s.preset).map_or("", |i| i.1);
                    egui::ComboBox::from_id_salt("tb-qr-preset").selected_text(cur).width(170.0).show_ui(ui, |ui| {
                        for (v, l) in items {
                            ui.selectable_value(&mut self.s.preset, v, l);
                        }
                    });
                } else {
                    kit::seg(ui, p, &mut self.s.preset, &items);
                }
                // The actions share the switch's row when all of them fit; otherwise they start a
                // row of their own, instead of leaving the last one or two on the next line.
                let btn_w = |label: &str| ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), egui::FontId::proportional(13.0), p.fg).size().x) + 46.0;
                let scan_w = btn_w(t("Quét ảnh…")).max(btn_w(t("Đang quét…")));
                let actions = scan_w + btn_w(t("Sao chép ảnh")) + btn_w(t("Lưu PNG")) + btn_w(t("Lưu SVG")) + btn_w(t("Sao chép nội dung")) + 13.0 + 30.0 + 16.0 + 7.0 * 8.0;
                let (new_row, short) = toolbar_fit(room, need, actions);
                // Beside the drop-down there is room for the scan button: two rows, not three.
                let tight = list && short;
                let rest = btn_w(t("Sao chép ảnh")) + btn_w(t("Lưu PNG")) + btn_w(t("Lưu SVG")) + 2.0 * 30.0 + 16.0 + 5.0 * 5.0;
                if new_row && !tight {
                    ui.end_row();
                }
                if short {
                    // Closer together, or the last icon alone took a third row at 900 px.
                    ui.spacing_mut().item_spacing.x = 5.0;
                }
                // `add_enabled`, not `add_enabled_ui`: buttons in a nested ui wrap inside it.
                let scanning = self.scan_rx.is_some();
                let r = ui.add_enabled(!scanning, |ui: &mut egui::Ui| kit::btn(ui, p, "search", if scanning { t("Đang quét…") } else { t("Quét ảnh…") }));
                if r.on_hover_text(t("Đọc mã QR trong một ảnh (Ctrl+O). Có thể kéo thả hoặc dán ảnh (Ctrl+V) vào trang.")).clicked() {
                    self.scan_dialog(ui.ctx());
                }
                if tight {
                    ui.end_row();
                } else {
                    kit::tb_sep(ui, p);
                }
                let mut made = false;
                let action = |ui: &mut egui::Ui, icon: &'static str, label: &'static str, tip: &'static str| ui.add_enabled(code.is_some(), |ui: &mut egui::Ui| kit::btn(ui, p, icon, label)).on_hover_text(tip).on_disabled_hover_text(t("Chưa có mã QR")).clicked();
                let copy_img = action(ui, "image", if tight && rest > room { "" } else { t("Sao chép ảnh") }, t("Sao chép mã QR vào bộ nhớ tạm dưới dạng ảnh (Ctrl+Shift+C)"));
                let png = action(ui, "save", t("Lưu PNG"), t("Lưu ảnh PNG (Ctrl+S)"));
                let svg = action(ui, "file", t("Lưu SVG"), t("Lưu ảnh vectơ SVG (sắc nét ở mọi cỡ)"));
                let svg_code = action(ui, "code", "", t("Sao chép mã SVG (để dán vào HTML hoặc Figma)"));
                if let Some(c) = code {
                    if copy_img {
                        self.copy_image(ui.ctx(), c);
                        made = true;
                    }
                    if png {
                        made |= self.save_png(ui.ctx(), c, payload);
                    }
                    if svg {
                        made |= self.save_svg(ui.ctx(), c, payload);
                    }
                    if svg_code {
                        let uri = self.logo.as_ref().and_then(|l| logo_data_uri(&l.img));
                        let svg = render_svg(c, self.s.margin as usize, self.s.module_px as usize, self.s.fg, self.s.bg, uri.as_deref().map(|u| (u, self.s.logo_pct)));
                        ui.ctx().copy_text(svg);
                        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép mã SVG"));
                        made = true;
                    }
                }
                let r = ui.add_enabled(!payload.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "copy", if short { "" } else { t("Sao chép nội dung") }));
                if r.on_hover_text(t("Sao chép chuỗi được mã hoá trong mã QR")).on_disabled_hover_text(t("Chưa có mã QR")).clicked() {
                    ui.ctx().copy_text(payload.to_string());
                    kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép nội dung"));
                    made = true;
                }
                crate::icons::show(ui, "keyboard", 16.0, p.fg3).on_hover_text(t("Phím tắt\nCtrl+S  lưu PNG (cả khi đang gõ)\nNgoài ô nhập:\nCtrl+Shift+C  sao chép ảnh mã QR\nCtrl+O  quét mã QR từ file ảnh\nCtrl+V  dán ảnh để quét · kéo thả ảnh vào trang để quét"));
                if made && code.is_some() {
                    self.remember(payload);
                }
            });
        });
        ui.painter().hline(ui.max_rect().x_range(), ui.min_rect().bottom() - 0.5, Stroke::new(1.0, p.border));
    }

    /// Renders the clipboard picture on a worker thread (with a logo and big modules it is up to
    /// 4096 px a side); `poll_jobs` puts it on the clipboard.
    fn copy_image(&mut self, ctx: &egui::Context, code: &QrCode) {
        if self.copy_rx.is_some() {
            return;
        }
        let (code, margin, px, fg, bg, logo) = (code.clone(), self.s.margin as usize, self.s.module_px as usize, self.s.fg, self.s.bg, self.logo_ref());
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let scale = export_scale(code.size, margin, px, MAX_CLIP_PX);
            let (side, rgb) = render_final(&code, margin, scale, fg, bg, logo.as_ref().map(|(i, p)| (&**i, *p)));
            let rgba: Vec<u8> = rgb.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect();
            let _ = tx.send(egui::ColorImage::from_rgba_unmultiplied([side, side], &rgba));
            ctx2.request_repaint();
        });
        self.copy_rx = Some(rx);
    }

    /// Asks where and writes the PNG on a worker thread; false when nothing was started.
    fn save_png(&mut self, ctx: &egui::Context, code: &QrCode, payload: &str) -> bool {
        if self.saving.is_some() {
            kit::toast(ctx, kit::Kind::Info, t("Đang lưu ảnh trước — thử lại sau giây lát"));
            return false;
        }
        let Some(path) = rfd::FileDialog::new().set_title(t("Lưu mã QR")).add_filter("PNG", &["png"]).set_file_name(export_name(self.s.preset, payload, "png")).save_file() else { return false };
        let path = crate::tb_image::save_target(path, "png", &[]);
        let code = code.clone();
        let (margin, px, fg, bg, logo) = (self.s.margin as usize, self.s.module_px as usize, self.s.fg, self.s.bg, self.logo_ref());
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let scale = export_scale(code.size, margin, px, MAX_EXPORT_PX);
            let (side, rgb) = render_final(&code, margin, scale, fg, bg, logo.as_ref().map(|(i, p)| (&**i, *p)));
            let r = png_bytes(side, rgb).and_then(|b| crate::tb_image::write_bytes_atomic(&path, &b)).map(|_| path);
            let _ = tx.send(r);
            ctx2.request_repaint();
        });
        self.saving = Some(rx);
        true
    }

    /// Asks where and writes the SVG; true when it was written.
    fn save_svg(&self, ctx: &egui::Context, code: &QrCode, payload: &str) -> bool {
        let Some(path) = rfd::FileDialog::new().set_title(t("Lưu mã QR")).add_filter("SVG", &["svg"]).set_file_name(export_name(self.s.preset, payload, "svg")).save_file() else { return false };
        let path = crate::tb_image::save_target(path, "svg", &[]);
        let uri = self.logo.as_ref().and_then(|l| logo_data_uri(&l.img));
        let svg = render_svg(code, self.s.margin as usize, self.s.module_px as usize, self.s.fg, self.s.bg, uri.as_deref().map(|u| (u, self.s.logo_pct)));
        match crate::theme::write_atomic(&path, &svg) {
            Ok(()) => {
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu {}", path.display())));
                true
            }
            Err(e) => {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được ảnh: {e}")));
                false
            }
        }
    }

    /// Puts the current code in the history (unless it is off, or this is a batch).
    fn remember(&mut self, payload: &str) {
        if !self.s.history || self.s.preset == Preset::Batch || payload.is_empty() {
            return;
        }
        push_history(&mut self.history, self.s.preset, payload, self.s.ecl, chrono::Utc::now().timestamp());
        save_history(&self.history);
    }

    /// Loads a history entry back into the form that made it (a Wi-Fi password is never kept, so
    /// it must be typed again), or as text when the form would not make the same code.
    fn restore(&mut self, ctx: &egui::Context, h: &HistoryItem) {
        self.s.ecl = h.ecl;
        match (h.kind, wifi_from_payload(&h.payload)) {
            (Preset::Wifi, Some(w)) => {
                let needs_pw = w.sec != WifiSec::Open;
                self.wifi = w;
                self.s.preset = Preset::Wifi;
                if needs_pw {
                    kit::toast(ctx, kit::Kind::Info, t("Mật khẩu Wi-Fi không được lưu: hãy nhập lại"));
                }
            }
            _ => match filled_from_payload(&h.payload).filter(|f| h.kind != Preset::Text && f.payload() == h.payload) {
                Some(f) => self.fill(f),
                None => {
                    self.text = h.payload.clone();
                    self.s.preset = Preset::Text;
                }
            },
        }
    }

    /// Puts a code's contents into its form and opens it.
    fn fill(&mut self, f: Filled) {
        self.s.preset = match f {
            Filled::Contact(c) => {
                self.contact = c;
                Preset::Contact
            }
            Filled::Email(e) => {
                self.email = e;
                Preset::Email
            }
            Filled::Phone(n) => {
                self.phone = n;
                Preset::Phone
            }
            Filled::Event(e) => {
                self.event = e;
                Preset::Event
            }
        };
    }

    // --- The form -----------------------------------------------------------------------

    fn form(&mut self, ui: &mut egui::Ui, p: &Palette, payload: &str) {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.spacing_mut().interact_size.y = 30.0;
        self.scan_card(ui, p);
        match self.s.preset {
            Preset::Text => {
                heading(ui, p, t("Nội dung"));
                let max = qr::max_bytes(self.s.ecl);
                // A long text scrolls in its box instead of pushing the settings off the page.
                egui::ScrollArea::vertical().id_salt("tb-qr-text").max_height(230.0).show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(&mut self.text)
                            .hint_text(t("Nhập văn bản hoặc đường dẫn, ví dụ https://example.com"))
                            .desired_rows(6)
                            .desired_width(f32::INFINITY)
                            .margin(BOX_MARGIN),
                    );
                });
                let n = self.text.len();
                let color = if n > max { kit::bad_text(p) } else { p.fg3 };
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
                                .align(egui::Align2::LEFT_CENTER),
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
                two(ui, |ui| field(ui, p, t("Họ"), &mut self.contact.family, "Nguyễn"), |ui| field(ui, p, t("Tên đệm và tên"), &mut self.contact.given, t("Văn An")));
                two(ui, |ui| field(ui, p, t("Công ty"), &mut self.contact.org, ""), |ui| field(ui, p, t("Chức danh"), &mut self.contact.title, ""));
                two(ui, |ui| field(ui, p, t("Điện thoại"), &mut self.contact.phone, "+84 912 345 678"), |ui| field(ui, p, "Email", &mut self.contact.email, "ten@example.com"));
                field(ui, p, t("Trang web"), &mut self.contact.url, "https://");
                field(ui, p, t("Địa chỉ"), &mut self.contact.address, "");
                label(ui, p, t("Ghi chú"));
                ui.add(egui::TextEdit::multiline(&mut self.contact.note).desired_rows(2).desired_width(f32::INFINITY).margin(BOX_MARGIN));
            }
            Preset::Email => {
                heading(ui, p, t("Thư điện tử"));
                field(ui, p, t("Người nhận"), &mut self.email.to, "ten@example.com");
                field(ui, p, t("Tiêu đề thư"), &mut self.email.subject, "");
                label(ui, p, t("Nội dung thư"));
                ui.add(egui::TextEdit::multiline(&mut self.email.body).desired_rows(4).desired_width(f32::INFINITY).margin(BOX_MARGIN));
            }
            Preset::Phone => {
                heading(ui, p, t("Điện thoại / SMS"));
                field(ui, p, t("Số điện thoại"), &mut self.phone.number, "+84 912 345 678");
                label(ui, p, t("Tin nhắn SMS (tuỳ chọn)"));
                ui.add(egui::TextEdit::multiline(&mut self.phone.message).hint_text(t("Để trống để tạo mã gọi điện")).desired_rows(3).desired_width(f32::INFINITY).margin(BOX_MARGIN));
            }
            Preset::Event => self.event_form(ui, p),
            Preset::Batch => self.batch_form(ui, p),
        }
        let issues = match self.s.preset {
            Preset::Wifi => wifi_issues(&self.wifi),
            Preset::Contact => contact_issues(&self.contact),
            Preset::Email => email_issues(&self.email),
            Preset::Phone => phone_issues(&self.phone),
            Preset::Event => event_issues(&self.event),
            Preset::Text | Preset::Batch => Vec::new(),
        };
        for i in issues {
            warn(ui, p, i.text());
        }

        if self.s.preset != Preset::Text && !payload.is_empty() {
            ui.add_space(6.0);
            label(ui, p, t("Chuỗi được mã hoá"));
            egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(6).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let shown: String = if payload.chars().count() > 600 { payload.chars().take(600).chain("…".chars()).collect() } else { payload.to_string() };
                ui.add(egui::Label::new(RichText::new(shown).monospace().size(11.5).color(p.fg2)).wrap());
            });
        }

    }

    /// The code's look (level, size, colours, logo) and the history: under the form, or under the
    /// preview in a narrow window.
    fn look_form(&mut self, ui: &mut egui::Ui, p: &Palette) {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.spacing_mut().interact_size.y = 30.0;
        // Room for the label before a slider and its value after it.
        ui.spacing_mut().slider_width = (ui.available_width() - 210.0).clamp(100.0, 240.0);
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
            // The unit is cut from the whole text, so English says "1 module", not "1 modules".
            let whole = tf(format!("{} mô-đun", self.s.margin));
            let unit = whole.split_once(' ').map_or(String::new(), |x| format!(" {}", x.1));
            ui.add(egui::Slider::new(&mut self.s.margin, 0..=16).suffix(unit));
            ui.end_row();
        });

        ui.add_space(14.0);
        heading(ui, p, t("Màu sắc"));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new(t("Mã")).color(p.fg2));
            // White on a white page (or black on a dark one) has no edge of its own.
            let edge = Stroke::new(1.0, crate::theme::border2(p));
            let r = egui::color_picker::color_edit_button_srgb(ui, &mut self.s.fg).on_hover_text(t("Màu mô-đun tối"));
            ui.painter().rect_stroke(r.rect, 6.0, edge, egui::StrokeKind::Inside);
            ui.add_space(8.0);
            ui.label(RichText::new(t("Nền")).color(p.fg2));
            let r = egui::color_picker::color_edit_button_srgb(ui, &mut self.s.bg).on_hover_text(t("Màu nền và lề"));
            ui.painter().rect_stroke(r.rect, 6.0, edge, egui::StrokeKind::Inside);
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

        ui.add_space(14.0);
        self.logo_form(ui, p);
        ui.add_space(14.0);
        self.history_form(ui, p);
        ui.add_space(10.0);
        hint(ui, p, t("Mọi thứ được tạo ngay trên máy này; không có dữ liệu nào được gửi đi."));
    }

    fn event_form(&mut self, ui: &mut egui::Ui, p: &Palette) {
        heading(ui, p, t("Sự kiện lịch"));
        field(ui, p, t("Tiêu đề"), &mut self.event.title, t("Họp nhóm"));
        field(ui, p, t("Địa điểm"), &mut self.event.location, "");
        ui.checkbox(&mut self.event.all_day, t("Cả ngày"));
        // Tomorrow, as an example: a fixed date is in the past sooner or later.
        let day = (chrono::Local::now().date_naive() + chrono::Duration::days(1)).format("%Y-%m-%d").to_string();
        let (from, to) = if self.event.all_day { (day.clone(), day) } else { (format!("{day} 09:00"), format!("{day} 10:00")) };
        two(ui, |ui| field(ui, p, t("Bắt đầu"), &mut self.event.start, &from), |ui| field(ui, p, t("Kết thúc (tuỳ chọn)"), &mut self.event.end, &to));
        ui.horizontal_wrapped(|ui| {
            use chrono::Timelike;
            let now = chrono::Local::now().naive_local();
            let fmt = if self.event.all_day { "%Y-%m-%d" } else { "%Y-%m-%d %H:%M" };
            let next_hour = now.date().and_hms_opt(now.hour(), 0, 0).unwrap_or(now) + chrono::Duration::hours(1);
            if kit::btn(ui, p, "clock", t("Giờ tới")).on_hover_text(t("Bắt đầu ở giờ tròn kế tiếp, kéo dài 1 giờ")).clicked() {
                self.event.start = next_hour.format(fmt).to_string();
                self.event.end = (next_hour + chrono::Duration::hours(1)).format(fmt).to_string();
            }
            if kit::btn(ui, p, "calendar", t("Ngày mai 9:00")).clicked() {
                let t9 = (now.date() + chrono::Duration::days(1)).and_hms_opt(9, 0, 0).unwrap_or(now);
                self.event.start = t9.format(fmt).to_string();
                self.event.end = (t9 + chrono::Duration::hours(1)).format(fmt).to_string();
            }
        });
        if let Some(s) = parse_when(&self.event.start, self.event.all_day) {
            let f = if self.event.all_day { "%d/%m/%Y" } else { "%d/%m/%Y %H:%M" };
            let end = parse_when(&self.event.end, self.event.all_day).filter(|e| *e >= s);
            let text = match end {
                Some(e) => format!("{} → {}", s.format(f), e.format(f)),
                None => s.format(f).to_string(),
            };
            hint(ui, p, &tf(format!("Thời gian: {text}")));
        } else {
            hint(ui, p, t("Nhập ngày giờ dạng 2025-12-31 09:00 hoặc 31/12/2025 09:00 (giờ trên máy này)."));
        }
        label(ui, p, t("Mô tả"));
        ui.add(egui::TextEdit::multiline(&mut self.event.note).desired_rows(2).desired_width(f32::INFINITY).margin(BOX_MARGIN));
    }

    /// The codes copied or saved before: search, load back, copy, delete.
    fn history_form(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let (open, _) = kit::section(ui, p, "tb-qr-history", t("Lịch sử"), self.history.len(), true, None);
        if !open {
            return;
        }
        let ctx = ui.ctx().clone();
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.s.history, t("Ghi lại mã đã sao chép hoặc lưu"));
            if !self.history.is_empty() && kit::btn(ui, p, "trash", t("Xoá tất cả")).on_hover_text(t("Xoá toàn bộ lịch sử (có hỏi lại)")).clicked() {
                self.confirm_clear = true;
            }
        });
        if self.history.is_empty() {
            hint(ui, p, &tf(format!("Chưa có mã nào. Mã được ghi khi bạn sao chép hoặc lưu (tối đa {HISTORY_MAX}).")));
            return;
        }
        // Also while a search is typed: the box used to go at six entries and its filter stayed on.
        if self.history.len() > 6 || !self.history_filter.is_empty() {
            ui.add(egui::TextEdit::singleline(&mut self.history_filter).hint_text(t("Tìm trong lịch sử…")).desired_width(f32::INFINITY).min_size(Vec2::new(0.0, 30.0)).align(egui::Align2::LEFT_CENTER));
        }
        let needle = self.history_filter.trim().to_lowercase();
        let mut load = None;
        let mut remove = None;
        let mut shown = 0;
        for (i, h) in self.history.iter().enumerate() {
            let title = history_title(h);
            if !needle.is_empty() && !title.to_lowercase().contains(&needle) && !h.payload.to_lowercase().contains(&needle) {
                continue;
            }
            shown += 1;
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                let icon = match h.kind {
                    Preset::Wifi => "globe",
                    Preset::Contact => "file",
                    Preset::Email => "note",
                    Preset::Phone => "hash",
                    Preset::Event => "calendar",
                    Preset::Text | Preset::Batch => "qr",
                };
                crate::icons::show(ui, icon, 14.0, p.fg3);
                let when = chrono::DateTime::from_timestamp(h.at, 0).map(|d| d.with_timezone(&chrono::Local).format("%d/%m %H:%M").to_string()).unwrap_or_default();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "trash", t("Xoá khỏi lịch sử")).clicked() {
                        remove = Some(i);
                    }
                    if kit::icon_btn(ui, p, "copy", t("Sao chép nội dung")).clicked() {
                        ctx.copy_text(h.payload.clone());
                        kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép nội dung"));
                    }
                    ui.label(RichText::new(when).size(11.0).color(p.fg3));
                    // Left to right again, or a short title sits at the right, by its date.
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let w = ui.available_width() - 4.0;
                        let r = ui.add(egui::Label::new(RichText::new(kit::elide(ui, &title, w, 12.5)).size(12.5).color(p.fg)).selectable(false).sense(egui::Sense::click()));
                        let preview: String = h.payload.chars().take(300).collect();
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tf(format!("Bấm để tạo lại mã này (mức {})\n\n{preview}", h.ecl.letter()))).clicked() {
                            load = Some(i);
                        }
                    });
                });
            });
        }
        if shown == 0 {
            hint(ui, p, t("Không có mã nào khớp."));
        }
        hint(ui, p, t("Lịch sử chỉ nằm trên máy này. Mật khẩu Wi-Fi không bao giờ được lưu."));
        if let Some(i) = load {
            let h = self.history[i].clone();
            self.restore(&ctx, &h);
        }
        if let Some(i) = remove {
            self.history.remove(i);
            save_history(&self.history);
        }
    }

    /// The last scan's result, above the form.
    fn scan_card(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.scan_rx.is_some() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                ui.label(RichText::new(t("Đang tìm mã QR trong ảnh…")).color(p.fg2));
            });
            ui.add_space(8.0);
            return;
        }
        let Some((name, result)) = self.scanned.clone() else { return };
        let mut close = false;
        let mut use_text = None;
        let mut use_wifi = None;
        let mut use_form = None;
        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let ok = result.is_ok();
                crate::icons::show(ui, if ok { "qr" } else { "alert" }, 15.0, if ok { p.accent } else { kit::RED });
                let title = match &result {
                    Ok(_) => t("Kết quả quét"),
                    Err(ScanErr::Open(_)) => t("Không mở được ảnh"),
                    Err(ScanErr::NoCode(_)) => t("Không đọc được mã"),
                };
                ui.label(RichText::new(title).size(13.0).font(egui::FontId::new(13.0, crate::theme::semibold())).color(p.fg));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "x", t("Đóng")).clicked() {
                        close = true;
                    }
                    let w = ui.available_width() - 4.0;
                    ui.label(RichText::new(kit::elide(ui, &name, w, 11.5)).size(11.5).color(p.fg3)).on_hover_text(&name);
                });
            });
            match &result {
                Ok(text) => {
                    let shown: String = if text.chars().count() > 800 { text.chars().take(800).chain("…".chars()).collect() } else { text.clone() };
                    // A long text scrolls here instead of pushing the buttons and the form off the page.
                    egui::ScrollArea::vertical().id_salt("tb-qr-scan-text").max_height(140.0).auto_shrink([false, true]).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(shown).monospace().size(12.0).color(p.fg)).wrap().selectable(true));
                    });
                    // A Wi-Fi code: its network, its password to copy, and the form to make it again.
                    let mut wifi = wifi_from_payload(text);
                    if let Some(w) = &mut wifi {
                        w.password = wifi_password(text).unwrap_or_default();
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().interact_size.y = 20.0;
                            crate::icons::show(ui, "globe", 14.0, p.fg3);
                            let w2 = ui.available_width() - 4.0;
                            ui.label(RichText::new(kit::elide(ui, &tf(format!("Wi-Fi: {}", w.ssid)), w2, 12.5)).size(12.5).color(p.fg)).on_hover_text(&w.ssid);
                        });
                    }
                    let link = (text.starts_with("http://") || text.starts_with("https://")) && !text.contains(char::is_whitespace);
                    ui.horizontal_wrapped(|ui| {
                        if let Some(w) = &wifi {
                            if !w.password.is_empty() && kit::btn(ui, p, "key", t("Sao chép mật khẩu")).on_hover_text(t("Sao chép mật khẩu Wi-Fi trong mã")).clicked() {
                                ui.ctx().copy_text(w.password.clone());
                                kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép mật khẩu"));
                            }
                            if kit::btn(ui, p, "edit", t("Mở trong form Wi-Fi")).on_hover_text(t("Điền tên mạng, bảo mật và mật khẩu vào form Wi-Fi")).clicked() {
                                use_wifi = Some(w.clone());
                            }
                        }
                        if let Some(f) = filled_from_payload(text) {
                            if kit::btn(ui, p, "edit", t("Mở trong form")).on_hover_text(t("Điền nội dung vào form cùng loại để sửa; phần form không có ô sẽ bị bỏ qua")).clicked() {
                                use_form = Some(f);
                            }
                        }
                        if kit::btn(ui, p, "copy", t("Sao chép")).clicked() {
                            ui.ctx().copy_text(text.clone());
                            kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép nội dung"));
                        }
                        if kit::btn(ui, p, "text", t("Dùng làm nội dung")).on_hover_text(t("Đưa nội dung vào ô Văn bản / URL để tạo lại mã")).clicked() {
                            use_text = Some(text.clone());
                        }
                        if link && kit::btn(ui, p, "external", t("Mở liên kết")).on_hover_text(text).clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(text));
                        }
                    });
                    if link {
                        // A line of its own: beside the button it broke under it in a narrow form.
                        hint(ui, p, t("Đường dẫn — kiểm tra kỹ trước khi mở"));
                    }
                }
                Err(ScanErr::Open(e)) => {
                    ui.add(egui::Label::new(RichText::new(e).size(12.0).color(p.fg2)).wrap());
                    hint(ui, p, t("Hỗ trợ PNG, JPEG, GIF, WebP, BMP, ICO và SVG."));
                }
                Err(ScanErr::NoCode(e)) => {
                    hint(ui, p, t("Hãy dùng ảnh rõ nét, mã nằm trọn trong khung, đủ lề sáng xung quanh và không bị méo phối cảnh nhiều."));
                    ui.label(RichText::new(e).size(11.0).color(p.fg3));
                }
            }
        });
        ui.add_space(10.0);
        if close {
            self.scanned = None;
        }
        if let Some(w) = use_wifi {
            self.wifi = w;
            self.s.preset = Preset::Wifi;
            self.scanned = None;
        }
        if let Some(f) = use_form {
            self.fill(f);
            self.scanned = None;
        }
        if let Some(text) = use_text {
            self.text = text;
            self.s.preset = Preset::Text;
            self.scanned = None;
        }
    }

    fn batch_form(&mut self, ui: &mut egui::Ui, p: &Palette) {
        heading(ui, p, t("Tạo hàng loạt"));
        hint(ui, p, t("Mỗi dòng là một mã QR riêng; dòng trống được bỏ qua."));
        hint(ui, p, t("Dán hai cột từ Excel (tên file ⇥ nội dung) để tự đặt tên cho từng file."));
        ui.horizontal(|ui| {
            let r = ui.add_enabled(self.batch.is_none(), |ui: &mut egui::Ui| kit::btn(ui, p, "folder", t("Nhập từ file…")));
            if r.on_hover_text(t("Thêm các dòng của một file .txt, .csv hoặc .tsv vào cuối danh sách")).on_disabled_hover_text(t("Đang lưu mã — đợi xong hoặc bấm Dừng")).clicked() {
                self.import_batch_file(ui.ctx());
            }
        });
        // A list of hundreds of lines scrolls: the save button stays right under it.
        egui::ScrollArea::vertical().id_salt("tb-qr-batch").max_height(240.0).show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut self.batch_text)
                    .hint_text("https://example.com/a\nhttps://example.com/b\n…")
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(8)
                    .desired_width(f32::INFINITY)
                    .margin(BOX_MARGIN),
            );
        });
        let text = self.batch_text.clone();
        let lines = batch_lines(&text);
        let max = qr::max_bytes(self.s.ecl);
        let too_long = lines.iter().filter(|l| batch_entry(l).1.len() > max).count();
        ui.horizontal(|ui| {
            ui.label(RichText::new(tf(format!("{} mã", lines.len()))).size(11.5).color(p.fg3));
            // Every code of the list can be looked at, not only the first.
            let n = lines.len();
            self.batch_at = self.batch_at.min(n.saturating_sub(1));
            if n > 1 {
                if ui.add_enabled(self.batch_at > 0, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-left", t("Xem mã trước"))).clicked() {
                    self.batch_at -= 1;
                }
                ui.label(RichText::new(format!("{} / {n}", self.batch_at + 1)).size(11.5).color(p.fg2));
                if ui.add_enabled(self.batch_at + 1 < n, |ui: &mut egui::Ui| kit::icon_btn(ui, p, "chevron-right", t("Xem mã kế tiếp"))).clicked() {
                    self.batch_at += 1;
                }
            }
            if too_long > 0 {
                ui.label(RichText::new(tf(format!("· {too_long} dòng quá dài sẽ bị bỏ qua"))).size(11.5).color(kit::bad_text(p)));
            }
            if !self.batch_text.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::icon_btn(ui, p, "x", t("Xoá nội dung")).clicked() {
                        self.batch_text.clear();
                    }
                });
            }
        });
        label(ui, p, t("Định dạng file"));
        kit::seg(ui, p, &mut self.s.batch_svg, &[(false, "PNG"), (true, "SVG")]);
        ui.checkbox(&mut self.s.batch_named, t("Đặt tên file theo nội dung (001-example-com.png)"));
        if let Some(line) = lines.get(self.batch_at) {
            let ext = if self.s.batch_svg { "svg" } else { "png" };
            hint(ui, p, &tf(format!("Ví dụ: {}.{ext}", entry_stem(self.batch_at, lines.len(), line, self.s.batch_named))));
        }
        ui.add_space(4.0);
        match &self.batch {
            Some(job) => {
                let done = job.done.load(std::sync::atomic::Ordering::Relaxed);
                ui.add(egui::ProgressBar::new(done as f32 / job.total.max(1) as f32).desired_height(8.0).fill(p.accent));
                let mut stop = false;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tf(format!("Đang lưu {done} / {}", job.total))).size(12.0).color(p.fg2));
                    if kit::btn(ui, p, "stop", t("Dừng")).clicked() {
                        stop = true;
                    }
                });
                if stop {
                    job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            }
            None => {
                let ok = !lines.is_empty();
                let label = tf(format!("Lưu {} mã vào thư mục…", lines.len()));
                if ui.add_enabled(ok, kit::primary(label, p).min_size(Vec2::new(0.0, 30.0))).on_hover_text(t("Chọn thư mục; file trùng tên không bị ghi đè mà được thêm số")).clicked() {
                    self.start_batch(ui.ctx());
                }
            }
        }
    }

    fn logo_form(&mut self, ui: &mut egui::Ui, p: &Palette) {
        heading(ui, p, t("Logo ở giữa"));
        let loading = self.logo_rx.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if let Some(l) = &self.logo {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(30.0), egui::Sense::hover());
                ui.painter().rect(r, 4.0, Color32::from_rgb(self.s.bg[0], self.s.bg[1], self.s.bg[2]), Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
                let (lw, lh) = (l.img.width().max(1) as f32, l.img.height().max(1) as f32);
                let k = (24.0 / lw).min(24.0 / lh);
                ui.painter().image(l.tex.id(), egui::Rect::from_center_size(r.center(), Vec2::new(lw * k, lh * k)), egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                ui.label(RichText::new(kit::elide(ui, &l.name, 140.0, 12.0)).size(12.0).color(p.fg2)).on_hover_text(&l.name);
            }
            let label = if loading { t("Đang mở…") } else if self.logo.is_some() { t("Đổi logo…") } else { t("Chọn logo…") };
            if ui.add_enabled(!loading, |ui: &mut egui::Ui| kit::btn(ui, p, "image", label)).clicked() {
                self.pick_logo(ui.ctx());
            }
            if self.logo.is_some() && kit::btn(ui, p, "trash", t("Bỏ logo")).clicked() {
                self.logo = None;
            }
        });
        if self.logo.is_some() {
            egui::Grid::new("tb-qr-logo").num_columns(2).spacing(Vec2::new(10.0, 8.0)).show(ui, |ui| {
                ui.label(RichText::new(t("Cỡ logo")).color(p.fg2));
                ui.add(egui::Slider::new(&mut self.s.logo_pct, LOGO_MIN..=LOGO_MAX).suffix("%"));
                ui.end_row();
            });
            if let Some(Ok(code)) = self.cache.as_ref().map(|c| &c.2) {
                let cover = logo_coverage(code.size, self.s.logo_pct) * 100.0;
                let budget = code.ecl.recovery() as f32;
                if cover > budget * 0.8 {
                    warn(ui, p, &tf(format!("Logo che ~{cover:.0}% mã, gần hết khả năng sửa lỗi (~{budget:.0}%). Hãy thu nhỏ logo hoặc dùng mức H.")));
                } else {
                    hint(ui, p, &tf(format!("Logo che ~{cover:.0}% mã; mức {} sửa được ~{budget:.0}%.", code.ecl.letter())));
                }
            }
        } else {
            hint(ui, p, t("Logo được đặt giữa mã trên nền màu nền; nên dùng mức sửa lỗi H."));
        }
    }

    // --- The preview --------------------------------------------------------------------

    fn preview(&self, ui: &mut egui::Ui, p: &Palette, enc: Option<&Encoded>, height: f32) {
        let width = ui.available_width();
        // The empty state's icon tile is bg2, the colour of this pane: draw it in bg instead.
        let mut tile = *p;
        tile.bg2 = p.bg;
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
                        Preset::Event => t("Nhập thời gian bắt đầu của sự kiện."),
                        Preset::Batch => t("Nhập mỗi dòng một nội dung; mã của dòng đầu hiện ở đây."),
                    };
                    kit::empty_state(ui, &tile, "qr", RichText::new(t("Chưa có mã QR")).size(15.0).color(p.fg), help, |_| {});
                });
            }
            Some(Err(EncodeError::TooLong { len, max })) => {
                ui.allocate_ui(Vec2::new(width, height), |ui| {
                    ui.set_min_size(Vec2::new(width, height));
                    let help = tf(format!("{len} byte, tối đa {max} byte ở mức {}. Hãy rút gọn nội dung hoặc chọn mức sửa lỗi thấp hơn.", self.s.ecl.letter()));
                    kit::empty_state(ui, &tile, "alert", RichText::new(t("Nội dung quá dài cho một mã QR")).size(15.0).color(p.fg), &help, |_| {});
                });
            }
            Some(Ok(code)) => {
                let info_h = 96.0;
                // The size really drawn (whole pixels a module): the code starts at the same height
                // whatever its version, and the rows under it keep their distance.
                let total = code.size + 2 * self.s.margin as usize;
                let side = total as f32 * module_side(width.min(height - info_h).clamp(80.0, 640.0), total, ui.ctx().pixels_per_point());
                ui.vertical_centered(|ui| {
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
                    self.paint_code(ui, p, rect, code);
                    resp.on_hover_text(tf(format!("Phiên bản {} · mặt nạ {}", code.version, code.mask)));
                    ui.add_space(10.0);
                    let margin = self.s.margin as usize;
                    let scale = export_scale(code.size, margin, self.s.module_px as usize, MAX_EXPORT_PX);
                    let px = (code.size + 2 * margin) * scale;
                    let badges = [
                        tf(format!("Phiên bản {}", code.version)),
                        tf(format!("{0}×{0} mô-đun", code.size)),
                        tf(format!("Mức {} · ~{}%", code.ecl.letter(), code.ecl.recovery())),
                        tf(format!("{} / {} byte", code.data_len, code.capacity())),
                        tf(format!("PNG {px}×{px} px")),
                    ];
                    // Badges are frames, which never wrap by themselves, and a wrapping row is not
                    // centred: the rows are made here from the measured widths (text + 2 × 6 px).
                    let widths: Vec<f32> = badges.iter().map(|s| ui.fonts_mut(|f| f.layout_no_wrap(s.clone(), egui::FontId::proportional(11.0), p.fg2).size().x) + 12.0).collect();
                    ui.spacing_mut().interact_size.y = 20.0;
                    for (row, w) in badge_rows(&widths, 6.0, width) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                            for s in &badges[row] {
                                kit::badge(ui, p, s);
                            }
                        });
                    }
                    ui.add_space(4.0);
                    kit::centered_row(ui, |ui| {
                        match self.check.as_ref().and_then(|c| c.1) {
                            None => {
                                ui.add(egui::Spinner::new().size(12.0).color(p.fg3));
                                ui.label(RichText::new(t("Đang quét thử…")).size(11.5).color(p.fg3));
                            }
                            Some(true) => {
                                crate::icons::show(ui, "check", 14.0, kit::GREEN);
                                ui.label(RichText::new(t("Quét thử: đọc được")).size(11.5).color(p.fg2))
                                    .on_hover_text(t("Ảnh xuất ra đã được máy quét tích hợp đọc lại thành công"));
                            }
                            Some(false) => {
                                crate::icons::show(ui, "alert", 14.0, kit::RED);
                                ui.label(RichText::new(t("Quét thử: không đọc được")).size(11.5).color(p.fg2))
                                    .on_hover_text(t("Thử thu nhỏ logo, chọn mức sửa lỗi cao hơn hoặc tăng độ tương phản"));
                            }
                        }
                    });
                    if self.saving.is_some() {
                        kit::centered_row(ui, |ui| {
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
        let rect = self.paint_modules(ui, p, rect, code);
        let Some(logo) = &self.logo else { return };
        let margin = self.s.margin as usize;
        let total = (code.size + 2 * margin) as f32;
        let module = rect.width() / total;
        let (start, cleared, inner) = logo_box(code.size, margin, self.s.logo_pct);
        let clear = egui::Rect::from_min_size(rect.min + Vec2::splat(start as f32 * module), Vec2::splat(cleared as f32 * module));
        ui.painter().rect_filled(clear, 0.0, Color32::from_rgb(self.s.bg[0], self.s.bg[1], self.s.bg[2]));
        let (lw, lh) = (logo.img.width().max(1) as f32, logo.img.height().max(1) as f32);
        let k = (inner as f32 * module / lw).min(inner as f32 * module / lh);
        let r = egui::Rect::from_center_size(clear.center(), Vec2::new(lw * k, lh * k));
        ui.painter().image(logo.tex.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    }

    /// Returns the square the code (with its quiet zone) was drawn in.
    fn paint_modules(&self, ui: &egui::Ui, p: &Palette, rect: egui::Rect, code: &QrCode) -> egui::Rect {
        let margin = self.s.margin as usize;
        let total = (code.size + 2 * margin) as f32;
        let ppp = ui.ctx().pixels_per_point();
        let module = module_side(rect.width(), code.size + 2 * margin, ppp);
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
        area
    }
}

// --- Small form helpers -------------------------------------------------------------------

/// How the toolbar's actions sit in `room` next to a switch `seg` wide: (on a row of their own,
/// the last label dropped because even a whole row is too short).
fn toolbar_fit(room: f32, seg: f32, actions: f32) -> (bool, bool) {
    (seg + 8.0 + actions > room, actions > room)
}

/// One module's side when `total` of them share `width` points: whole screen pixels from 2 px on.
fn module_side(width: f32, total: usize, ppp: f32) -> f32 {
    let raw = width * ppp / total as f32;
    // The small extra: a width made of whole pixels must not lose one to rounding.
    if raw >= 1.999 { (raw + 0.001).floor() / ppp } else { width / total as f32 }
}

/// Splits items `widths` wide into rows no wider than `room`: each row's items and its width.
fn badge_rows(widths: &[f32], gap: f32, room: f32) -> Vec<(std::ops::Range<usize>, f32)> {
    let mut rows = Vec::new();
    let (mut start, mut w) = (0, 0.0);
    for (i, x) in widths.iter().enumerate() {
        let next = if i == start { *x } else { w + gap + x };
        if i > start && next > room {
            rows.push((start..i, w));
            (start, w) = (i, *x);
        } else {
            w = next;
        }
    }
    if start < widths.len() {
        rows.push((start..widths.len(), w));
    }
    rows
}

/// The long boxes' inner margin: their text starts where that of the one-line boxes does.
const BOX_MARGIN: egui::Margin = egui::Margin::symmetric(11, 6);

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
        // The form's 30 px rows would leave a gap of two lines between two warnings.
        ui.spacing_mut().interact_size.y = 18.0;
        let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
        crate::icons::paint(ui, r, "alert", 14.0, Color32::from_rgb(0xd9, 0x8a, 0x0b));
        ui.add(egui::Label::new(RichText::new(text).size(11.5).color(p.fg2)).wrap());
    });
}

/// A label over a one-line text box the full width.
fn field(ui: &mut egui::Ui, p: &Palette, name: &str, value: &mut String, hint_text: &str) -> egui::Response {
    label(ui, p, name);
    ui.add(egui::TextEdit::singleline(value).hint_text(hint_text).desired_width(f32::INFINITY).min_size(Vec2::new(0.0, 30.0)).align(egui::Align2::LEFT_CENTER))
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
        let svg = render_svg(&code, 4, 10, [0x11, 0x22, 0x33], [255, 255, 255], None);
        assert!(svg.contains("viewBox=\"0 0 29 29\"") && svg.contains("width=\"290\"") && svg.contains("fill=\"#112233\""));
        assert!(svg.contains("M4 4h7v1h-7z"), "top row of the first finder");
    }

    #[test]
    fn png_bytes_decode_back_and_still_scan() {
        let code = qr::encode(b"https://example.com", Ecl::M).unwrap();
        let (side, rgb) = render_rgb(&code, 4, 4, [0, 0, 0], [255, 255, 255]);
        let png = png_bytes(side, rgb).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!(img.width() as usize, side);
        assert_eq!(scan::scan_image(&img).unwrap(), "https://example.com");
        // A buffer of the wrong size is an error, not a panic.
        assert!(png_bytes(10, vec![0; 5]).is_err());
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

    fn gray_of(code: &QrCode, margin: usize, scale: usize, logo: Option<(&image::RgbaImage, u32)>) -> (usize, Vec<u8>) {
        let (side, rgb) = render_final(code, margin, scale, [0, 0, 0], [255, 255, 255], logo);
        (side, rgb.chunks(3).map(|c| c[0]).collect())
    }

    #[test]
    fn reed_solomon_corrects_up_to_half_the_check_codewords() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for ecc in [7usize, 10, 18, 30] {
            for _ in 0..40 {
                let n = 40 + rnd() as usize % 60;
                let data: Vec<u8> = (0..n - ecc).map(|_| rnd() as u8).collect();
                let mut block = data.clone();
                block.extend(qr::rs_remainder(&data, &qr::rs_divisor(ecc)));
                let good = block.clone();
                assert_eq!(qr::rs_correct(&mut block.clone(), ecc), Some(0));
                let k = rnd() as usize % (ecc / 2) + 1;
                for _ in 0..k {
                    let at = rnd() as usize % n;
                    block[at] ^= rnd() as u8 | 1;
                }
                assert!(qr::rs_correct(&mut block, ecc).is_some(), "ecc {ecc}, {k} errors");
                assert_eq!(block, good);
            }
        }
    }

    #[test]
    fn segments_numeric_and_alphanumeric() {
        let pack = |bits: &str| {
            let mut b = vec![0u8; bits.len() / 8 + 3];
            for (i, c) in bits.chars().enumerate() {
                if c == '1' {
                    b[i / 8] |= 1 << (7 - i % 8);
                }
            }
            b
        };
        assert_eq!(qr::parse_segments(&pack("0001000000100000000011000101011001100001100000"), 1).unwrap(), b"01234567");
        assert_eq!(qr::parse_segments(&pack("0010000000101001110011101110011100100001000000"), 1).unwrap(), b"AC-42");
    }

    #[test]
    fn scanner_reads_rendered_codes() {
        for text in ["HELLO", "https://example.com/a?b=c", "Xin chào thế giới", &"x".repeat(900)] {
            for ecl in Ecl::ALL {
                let code = qr::encode(text.as_bytes(), ecl).unwrap();
                for (margin, scale) in [(4, 3), (2, 5)] {
                    let (side, gray) = gray_of(&code, margin, scale, None);
                    let got = scan::scan_gray(&gray, side, side).map(|r| r.0).map_err(|e| format!("v{} {e}", code.version));
                    assert_eq!(got, Ok(text.as_bytes().to_vec()));
                }
            }
        }
        // Nothing to find in a blank picture.
        assert!(scan::scan_gray(&vec![255u8; 100 * 100], 100, 100).is_err());
    }

    #[test]
    fn scanner_handles_rotation_inversion_light_and_damage() {
        let text = "https://example.com/rotated";
        let code = qr::encode(text.as_bytes(), Ecl::H).unwrap();
        let (side, px) = gray_of(&code, 4, 6, None);
        for deg in [90.0f32, 180.0, 12.0, -25.0, 45.0] {
            let a = deg.to_radians();
            let out = side * 3 / 2;
            let (c, ci) = (out as f32 / 2.0, side as f32 / 2.0);
            let mut o = vec![255u8; out * out];
            for y in 0..out {
                for x in 0..out {
                    let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
                    let (sx, sy) = (dx * a.cos() + dy * a.sin() + ci, -dx * a.sin() + dy * a.cos() + ci);
                    if sx >= 0.0 && sy >= 0.0 && (sx as usize) < side && (sy as usize) < side {
                        // Light from one side, as in a photo.
                        let light = 150.0 + 100.0 * x as f32 / out as f32;
                        o[y * out + x] = (px[sy as usize * side + sx as usize] as f32 / 255.0 * light) as u8;
                    }
                }
            }
            assert_eq!(scan::scan_gray(&o, out, out).map(|r| r.0).map_err(|e| format!("{deg}°: {e}")), Ok(text.as_bytes().to_vec()));
        }
        let inverted: Vec<u8> = px.iter().map(|v| 255 - v).collect();
        assert_eq!(scan::scan_gray(&inverted, side, side).unwrap().0, text.as_bytes());
        let mut hole = px.clone();
        for y in side * 2 / 5..side * 3 / 5 {
            for x in side * 2 / 5..side * 3 / 5 {
                hole[y * side + x] = 255;
            }
        }
        let (bytes, fixed) = scan::scan_gray(&hole, side, side).unwrap();
        assert_eq!(bytes, text.as_bytes());
        assert!(fixed > 0);
        // Through the image crate, as a picked file would go.
        let img = image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(side as u32, side as u32, px).unwrap());
        assert_eq!(scan::scan_image(&img).unwrap(), text);
    }

    #[test]
    fn logo_box_is_centred_and_bounded() {
        for v in [1u8, 5, 10, 25, 40] {
            let n = qr::size_of(v);
            for pct in [LOGO_MIN, 20, LOGO_MAX, 99] {
                let (start, cleared, inner) = logo_box(n, 4, pct);
                assert_eq!((start - 4) * 2 + cleared, n, "centred v{v} {pct}%");
                assert!(inner + 2 == cleared && cleared <= n);
                assert!(inner as f32 <= n as f32 * 0.31 + 2.0);
            }
        }
        assert!(logo_coverage(qr::size_of(10), 30) > logo_coverage(qr::size_of(10), 10));
    }

    #[test]
    fn logo_codes_render_and_still_scan_at_level_h() {
        let mut logo = image::RgbaImage::new(40, 20);
        for (x, _, px) in logo.enumerate_pixels_mut() {
            *px = image::Rgba([200, (x * 6) as u8, 40, if x < 2 { 0 } else { 255 }]);
        }
        let text = "https://example.com/with-a-logo";
        let code = qr::encode(text.as_bytes(), Ecl::H).unwrap();
        let (side, rgb) = render_final(&code, 4, 8, [0, 0, 0], [255, 255, 255], Some((&logo, 20)));
        // The logo's colour shows in the middle.
        let mid = (side / 2 * side + side / 2) * 3;
        assert_eq!(rgb[mid], 200);
        assert!(verify(&code, 4, [0, 0, 0], [255, 255, 255], Some((&logo, 20)), text));
        assert!(verify(&code, 4, [0, 0, 0], [255, 255, 255], None, text));
        // A big logo at level L hides too much.
        let low = qr::encode(text.as_bytes(), Ecl::L).unwrap();
        assert!(!verify(&low, 4, [0, 0, 0], [255, 255, 255], Some((&logo, LOGO_MAX)), text));
        let uri = logo_data_uri(&logo).unwrap();
        assert!(uri.starts_with("data:image/png;base64,iVBORw0KGgo"));
        let svg = render_svg(&code, 4, 10, [0, 0, 0], [255, 255, 255], Some((&uri, 20)));
        assert!(svg.contains("<image ") && svg.contains(&uri) && svg.trim_end().ends_with("</svg>"));
    }

    #[test]
    fn batch_names_and_paths() {
        assert_eq!(batch_lines(" a \r\n\n  \nb\n"), vec!["a", "b"]);
        assert_eq!(slug("https://Example.com/Hello World?x=1", 40), "example-com-hello-world-x-1");
        assert_eq!(slug("  ***  ", 40), "");
        assert_eq!(slug("Tiếng Việt", 40), "tiếng-việt");
        assert_eq!(slug(&"a".repeat(80), 10).len(), 10);
        assert_eq!(batch_stem(6, 20, "https://a.com", true), "007-a-com");
        assert_eq!(batch_stem(6, 20, "https://a.com", false), "qr-007");
        assert_eq!(batch_stem(0, 12345, "!!", true), "qr-00001");
        let dir = std::path::Path::new("out");
        let taken = [dir.join("x.png"), dir.join("x-2.png")];
        assert_eq!(unique_path(dir, "x", "png", |p| taken.iter().any(|t| t == p)), dir.join("x-3.png"));
        assert_eq!(unique_path(dir, "y", "png", |p| taken.iter().any(|t| t == p)), dir.join("y.png"));
        let mut s = State::default();
        s.s.preset = Preset::Batch;
        s.batch_text = "\n first \nsecond".into();
        assert_eq!(s.payload(), "first");
    }

    #[test]
    fn event_dates_at_the_calendar_edge_never_panic() {
        // %Y takes "+262142" (chrono's max year): such dates are rejected, never added to.
        for start in ["+262142-12-31", "31/12/+262142", "+262142-12-31 09:00", "0000-01-01", "10000-01-01"] {
            for all_day in [true, false] {
                let e = Event { title: "x".into(), start: start.into(), all_day, ..Default::default() };
                assert_eq!(parse_when(start, all_day), None, "{start}");
                assert_eq!(event_payload(&e), "");
                assert!(event_issues(&e).contains(&Issue::StartBad));
            }
        }
        // The last valid day still gets its day-after end.
        let e = Event { title: "x".into(), start: "9999-12-31".into(), all_day: true, ..Default::default() };
        assert!(event_payload(&e).contains("DTEND;VALUE=DATE:"));
    }

    #[test]
    fn event_payloads() {
        let mut e = Event { title: "Họp, nhóm".into(), location: "Phòng 2".into(), start: "2025-12-31 09:00".into(), end: "31/12/2025 10:30".into(), ..Default::default() };
        assert_eq!(event_payload(&e), "BEGIN:VEVENT\r\nSUMMARY:Họp\\, nhóm\r\nDTSTART:20251231T090000\r\nDTEND:20251231T103000\r\nLOCATION:Phòng 2\r\nEND:VEVENT");
        // An end before the start is left out; a bad start gives no code.
        e.end = "2025-12-30 10:00".into();
        assert!(!event_payload(&e).contains("DTEND"));
        e.start = "31/12/2025".into();
        assert_eq!(event_payload(&e), "");
        // All day: dates only, the end is the day after the last day.
        e.all_day = true;
        e.end = "2026-01-02".into();
        let p = event_payload(&e);
        assert!(p.contains("DTSTART;VALUE=DATE:20251231\r\n") && p.contains("DTEND;VALUE=DATE:20260103\r\n"), "{p}");
        e.end.clear();
        assert!(event_payload(&e).contains("DTEND;VALUE=DATE:20260101\r\n"));
        assert!(parse_when("2024-02-30 10:00", false).is_none());
        assert!(parse_when("2024-02-29T23:59", false).is_some());
        assert!(parse_when("2024-02-29 08:00", true).is_some());
        assert_eq!(event_payload(&Event::default()), "");
        // The code it makes reads back.
        let mut s = State::default();
        s.s.preset = Preset::Event;
        s.event = Event { title: "X".into(), start: "2025-01-02 03:04".into(), ..Default::default() };
        assert!(s.current().1.unwrap().is_ok());
    }

    #[test]
    fn form_checks() {
        let w = |pw: &str, sec: WifiSec| wifi_issues(&Wifi { ssid: "Net".into(), password: pw.into(), sec, ..Default::default() });
        assert_eq!(w("", WifiSec::Wpa), vec![Issue::NoPassword]);
        assert_eq!(w("1234567", WifiSec::Wpa), vec![Issue::WpaTooShort]);
        assert!(w("12345678", WifiSec::Wpa).is_empty());
        assert_eq!(w(&"g".repeat(64), WifiSec::Wpa), vec![Issue::WpaTooLong]);
        assert!(w(&"f".repeat(64), WifiSec::Wpa).is_empty(), "64 hex digits are a raw key");
        assert!(w("abcde", WifiSec::Wep).is_empty() && w("0123456789", WifiSec::Wep).is_empty());
        assert_eq!(w("abcdef", WifiSec::Wep), vec![Issue::WepLength]);
        assert_eq!(w("ghijklmnop", WifiSec::Wep), vec![Issue::WepLength]);
        assert!(w("", WifiSec::Open).is_empty());
        assert!(wifi_issues(&Wifi::default()).is_empty());
        assert!(wifi_issues(&Wifi { ssid: "x".repeat(33), sec: WifiSec::Open, ..Default::default() }).contains(&Issue::SsidTooLong));

        assert!(looks_like_email("a.b+c@ex.com") && !looks_like_email("a@b") && !looks_like_email("a b@c.d") && !looks_like_email("@c.d") && !looks_like_email("a@@c.d") && !looks_like_email("a@c..d"));
        let c = Contact { email: "bad".into(), phone: "call me".into(), url: "example.com".into(), ..Default::default() };
        assert_eq!(contact_issues(&c), vec![Issue::EmailBad, Issue::PhoneBad, Issue::UrlNoScheme]);
        assert!(contact_issues(&Contact { email: "a@b.vn".into(), phone: "+84 (912) 345-678".into(), url: "https://a.vn".into(), ..Default::default() }).is_empty());
        assert!(email_issues(&Email { to: "a@b.com,c@d.org".into(), ..Default::default() }).is_empty());
        assert_eq!(email_issues(&Email { to: "a@b.com, nope".into(), ..Default::default() }), vec![Issue::EmailBad]);
        assert_eq!(phone_issues(&Phone { number: "09x1".into(), ..Default::default() }), vec![Issue::PhoneBad]);

        let e = |start: &str, end: &str| event_issues(&Event { title: "T".into(), start: start.into(), end: end.into(), ..Default::default() });
        assert!(e("2025-01-01 09:00", "2025-01-01 10:00").is_empty());
        assert_eq!(e("tomorrow", ""), vec![Issue::StartBad]);
        assert_eq!(e("2025-01-01 09:00", "soon"), vec![Issue::EndBad]);
        assert_eq!(e("2025-01-01 09:00", "2025-01-01 08:00"), vec![Issue::EndBeforeStart]);
        assert_eq!(event_issues(&Event { start: "2025-01-01 09:00".into(), ..Default::default() }), vec![Issue::TitleEmpty]);
        assert!(Issue::ALL_FOR_TEST.iter().all(|i| !i.text().is_empty()));
    }

    #[test]
    fn history_never_keeps_secrets_whatever_the_preset() {
        let mut h = Vec::new();
        // A scanned Wi-Fi code used as text still loses its password (any case of the prefix).
        push_history(&mut h, Preset::Text, "WIFI:T:WPA;S:Home;P:hunter22;;", Ecl::M, 1);
        assert_eq!(h.len(), 1);
        assert!(!h[0].payload.contains("hunter22") && h[0].payload.contains("S:Home"));
        push_history(&mut h, Preset::Text, "  wifi:S:Cafe;P:s3cret;;", Ecl::M, 2);
        assert!(!h[0].payload.contains("s3cret") && h[0].payload.contains("S:Cafe"));
        // One-time-password secrets are not stored at all.
        push_history(&mut h, Preset::Text, "otpauth://totp/Acme:me?secret=JBSWY3DPEHPK3PXP", Ecl::M, 3);
        push_history(&mut h, Preset::Text, "OTPAUTH-MIGRATION://offline?data=abc", Ecl::M, 4);
        assert_eq!(h.len(), 2);
        assert!(h.iter().all(|x| !x.payload.to_lowercase().contains("otpauth")));
        // Ordinary text is kept as is.
        assert_eq!(history_safe("https://example.com/wifi:x").as_deref(), Some("https://example.com/wifi:x"));
    }

    #[test]
    fn history_keeps_30_newest_without_wifi_passwords() {
        let mut h = Vec::new();
        let wifi = wifi_payload(&Wifi { ssid: "Nhà;1".into(), password: "secret;pw".into(), sec: WifiSec::Wpa, hidden: true, show: false });
        push_history(&mut h, Preset::Wifi, &wifi, Ecl::M, 1);
        assert_eq!(h[0].payload, r"WIFI:T:WPA;S:Nhà\;1;H:true;;");
        assert!(!h[0].payload.contains("secret"));
        let back = wifi_from_payload(&h[0].payload).unwrap();
        assert_eq!((back.ssid.as_str(), back.sec, back.hidden, back.password.as_str()), ("Nhà;1", WifiSec::Wpa, true, ""));
        assert_eq!(history_title(&h[0]), "Wi-Fi · Nhà;1");
        for i in 0..40 {
            push_history(&mut h, Preset::Text, &format!("item {i}"), Ecl::L, 10 + i);
        }
        assert_eq!(h.len(), HISTORY_MAX);
        assert_eq!(h[0].payload, "item 39");
        // The same content moves to the top instead of repeating.
        push_history(&mut h, Preset::Text, "item 20", Ecl::H, 99);
        assert_eq!(h.len(), HISTORY_MAX);
        assert_eq!((h[0].payload.as_str(), h[0].ecl), ("item 20", Ecl::H));
        assert_eq!(h.iter().filter(|x| x.payload == "item 20").count(), 1);
        push_history(&mut h, Preset::Text, "", Ecl::L, 0);
        assert_eq!(h[0].payload, "item 20");
        // Titles of the other kinds.
        let vc = vcard_payload(&Contact { family: "Nguyễn".into(), given: "An".into(), ..Default::default() });
        assert_eq!(history_title(&HistoryItem { kind: Preset::Contact, payload: vc, ecl: Ecl::M, at: 0 }), "Nguyễn An");
        assert_eq!(history_title(&HistoryItem { kind: Preset::Email, payload: "mailto:a@b.c?subject=x".into(), ecl: Ecl::M, at: 0 }), "a@b.c");
        assert_eq!(history_title(&HistoryItem { kind: Preset::Phone, payload: "SMSTO:0912:hi".into(), ecl: Ecl::M, at: 0 }), "0912");
        assert_eq!(history_title(&HistoryItem { kind: Preset::Text, payload: "line1\nline2".into(), ecl: Ecl::M, at: 0 }), "line1");
        // Saved and loaded as JSON.
        let json = serde_json::to_string(&h).unwrap();
        assert_eq!(serde_json::from_str::<Vec<HistoryItem>>(&json).unwrap(), h);
    }

    #[test]
    fn restoring_history_fills_the_form() {
        let ctx = egui::Context::default();
        let mut s = State::default();
        let item = HistoryItem { kind: Preset::Wifi, payload: "WIFI:T:WEP;S:Cafe;;".into(), ecl: Ecl::Q, at: 0 };
        s.restore(&ctx, &item);
        assert_eq!((s.s.preset, s.wifi.ssid.as_str(), s.wifi.sec, s.s.ecl), (Preset::Wifi, "Cafe", WifiSec::Wep, Ecl::Q));
        let item = HistoryItem { kind: Preset::Event, payload: "BEGIN:VEVENT\r\nEND:VEVENT".into(), ecl: Ecl::L, at: 0 };
        s.restore(&ctx, &item);
        assert_eq!((s.s.preset, s.text.as_str()), (Preset::Text, "BEGIN:VEVENT\r\nEND:VEVENT"));
        // History off: nothing is recorded (and nothing written).
        s.s.history = false;
        s.remember("x");
        assert!(s.history.is_empty());
    }

    #[test]
    fn old_settings_files_still_load() {
        let s: Settings = serde_json::from_str("{\"preset\":\"Wifi\",\"margin\":3}").unwrap();
        assert_eq!((s.preset, s.margin, s.logo_pct, s.batch_named, s.history), (Preset::Wifi, 3, 20, true, true));
        assert_eq!(Settings { logo_pct: 90, ..Default::default() }.sane().logo_pct, LOGO_MAX);
    }
}

#[cfg(test)]
mod scan_ui_tests {
    use super::*;

    #[test]
    fn big_pictures_are_scanned_small_first_then_capped() {
        assert_eq!(scan::scan_sides(0), vec![0]);
        assert_eq!(scan::scan_sides(800), vec![800]);
        assert_eq!(scan::scan_sides(scan::SCAN_FAST), vec![scan::SCAN_FAST]);
        assert_eq!(scan::scan_sides(3000), vec![scan::SCAN_FAST, 3000]);
        assert_eq!(scan::scan_sides(20_000), vec![scan::SCAN_FAST, scan::SCAN_MAX]);
    }

    #[test]
    fn scanned_wifi_gives_its_password_unescaped() {
        assert_eq!(wifi_password(r"WIFI:T:WPA;S:Cafe;P:s\;3cr\\et;;").as_deref(), Some(r"s;3cr\et"));
        assert_eq!(wifi_password("wifi:S:Cafe;P:abc;;").as_deref(), Some("abc"));
        assert_eq!(wifi_password("WIFI:T:nopass;S:Cafe;;"), None);
        assert_eq!(wifi_password("WIFI:S:Cafe;P:;;"), None);
        assert_eq!(wifi_password("https://x"), None);
        assert_eq!(wifi_password("WIFIé"), None);
        assert_eq!(wifi_password(""), None);
        let w = wifi_from_payload("wifi:S:Quán cà phê;T:WPA;;").unwrap();
        assert_eq!((w.ssid.as_str(), w.sec), ("Quán cà phê", WifiSec::Wpa));
    }

    #[test]
    fn transparent_parts_count_as_white() {
        let mut img = image::RgbaImage::new(3, 1);
        img.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        img.put_pixel(1, 0, image::Rgba([0, 0, 0, 255]));
        img.put_pixel(2, 0, image::Rgba([0, 0, 0, 128]));
        let g = scan::gray_on_white(&image::DynamicImage::ImageRgba8(img));
        assert_eq!(g.as_raw()[..2], [255, 0]);
        assert!((120..=135).contains(&g.as_raw()[2]));
        let rgb = image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 2, image::Rgb([255, 255, 255])));
        assert_eq!(scan::gray_on_white(&rgb).as_raw(), &vec![255u8; 4]);
    }

    #[test]
    fn a_code_on_a_transparent_background_and_a_saved_svg_scan() {
        let code = qr::encode(b"https://example.com/qr", Ecl::M).unwrap();
        // Black modules on a fully transparent background.
        let (side, rgb) = render_rgb(&code, 4, 4, [0, 0, 0], [255, 255, 255]);
        let rgba: Vec<u8> = rgb.chunks_exact(3).flat_map(|c| if c[0] > 127 { [0, 0, 0, 0] } else { [0, 0, 0, 255] }).collect();
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(side as u32, side as u32, rgba).unwrap());
        assert_eq!(scan::scan_image(&img).unwrap(), "https://example.com/qr");
        // The SVG this tool saves, at 1 px per module, scans back.
        let svg = render_svg(&code, 4, 1, [0, 0, 0], [255, 255, 255], None);
        let img = crate::tb_image::decode_picture(svg.as_bytes(), "qr.svg").unwrap();
        assert_eq!(scan::scan_image(&img).unwrap(), "https://example.com/qr");
    }

    #[test]
    fn an_unreadable_picture_is_an_open_error() {
        let dir = std::env::temp_dir().join(format!("devsuite-tbqr-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not a picture").unwrap();
        assert!(load_picture(&bad).is_err());
        assert!(load_picture(&dir.join("missing.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod pass9_tests {
    use super::*;

    #[test]
    fn two_column_batch_lines_name_their_files() {
        assert_eq!(batch_entry("menu\thttps://a.com/menu"), (Some("menu"), "https://a.com/menu"));
        assert_eq!(batch_entry(" Bàn 1 \t https://a.com/t/1 "), (Some("Bàn 1"), "https://a.com/t/1"));
        assert_eq!(batch_entry("https://a.com"), (None, "https://a.com"));
        assert_eq!(batch_entry("only-name\t  "), (None, "only-name"));
        assert_eq!(batch_entry("a\tb\tc"), (Some("a"), "b\tc"));
        assert_eq!(entry_stem(0, 3, "Bàn 1\thttps://a.com/t/1", false), "Bàn 1");
        assert_eq!(entry_stem(1, 3, "https://a.com/x", true), "002-a-com-x");
        assert_eq!(entry_stem(2, 3, "***\thttps://a.com/x", false), "qr-003");
        let mut s = State::default();
        s.s.preset = Preset::Batch;
        s.batch_text = "menu\thttps://a.com/menu\nb".into();
        assert_eq!(s.payload(), "https://a.com/menu");
    }

    #[test]
    fn typed_names_become_safe_file_stems() {
        assert_eq!(safe_stem("a/b:c*d?"), "a-b-c-d-");
        assert_eq!(safe_stem("  report.  "), "report");
        assert_eq!(safe_stem("CON"), "CON-");
        assert_eq!(safe_stem("com1.txt"), "com1.txt-");
        assert_eq!(safe_stem("COM10"), "COM10");
        assert_eq!(safe_stem("Lpt9"), "Lpt9-");
        assert_eq!(safe_stem("..."), "");
        assert_eq!(safe_stem(&"é".repeat(200)).chars().count(), 80);
        assert_eq!(safe_stem("tab\there"), "tab-here");
    }

    #[test]
    fn batch_files_lose_their_bom() {
        assert_eq!(batch_file_text(b"\xEF\xBB\xBFa\r\nb\n"), "a\r\nb\n");
        assert_eq!(batch_lines(&batch_file_text(b"\xEF\xBB\xBFa\r\nb\n")), vec!["a", "b"]);
        assert_eq!(batch_file_text(b"x\xFFy"), "x\u{FFFD}y");
    }
}

#[cfg(test)]
mod pass12_tests {
    use super::*;

    #[test]
    fn badges_break_into_rows_that_fit() {
        assert_eq!(badge_rows(&[], 6.0, 100.0), vec![]);
        assert_eq!(badge_rows(&[40.0, 40.0, 40.0], 10.0, 100.0), vec![(0..2, 90.0), (2..3, 40.0)]);
        // One wider than the room has a row of its own, never an empty row before it.
        assert_eq!(badge_rows(&[150.0, 20.0, 30.0], 10.0, 100.0), vec![(0..1, 150.0), (1..3, 60.0)]);
    }

    #[test]
    fn toolbar_actions_move_as_one_group() {
        assert_eq!(toolbar_fit(1600.0, 542.0, 690.0), (false, false));
        assert_eq!(toolbar_fit(1080.0, 542.0, 690.0), (true, false));
        assert_eq!(toolbar_fit(580.0, 542.0, 690.0), (true, true));
    }
}

#[cfg(test)]
mod pass10_tests {
    use super::*;

    #[test]
    fn saved_files_are_named_after_the_code_without_secrets() {
        assert_eq!(export_name(Preset::Text, "https://example.com/a", "png"), "qr-example-com-a.png");
        assert_eq!(export_name(Preset::Wifi, "WIFI:T:WPA;S:Cafe;P:pw;;", "svg"), "qr-wi-fi-cafe.svg");
        assert_eq!(export_name(Preset::Text, "otpauth://totp/x?secret=ABC", "png"), "qr.png");
        let n = export_name(Preset::Text, "WIFI:S:Home;P:hunter2;;", "png");
        assert!(n.contains("home") && !n.contains("hunter"), "{n}");
        assert_eq!(export_name(Preset::Text, "!!!", "png"), "qr.png");
        assert_eq!(export_name(Preset::Text, "", "svg"), "qr.svg");
    }

    #[test]
    fn all_day_events_and_nameless_contacts_have_titles() {
        let ev = event_payload(&Event { start: "2025-12-31".into(), all_day: true, ..Default::default() });
        assert_eq!(history_title(&HistoryItem { kind: Preset::Event, payload: ev, ecl: Ecl::M, at: 0 }), "20251231");
        let v = vcard_payload(&Contact { phone: "0912 345".into(), ..Default::default() });
        assert!(v.contains("\r\nFN:0912 345\r\n"), "{v}");
        let v = vcard_payload(&Contact { org: "Acme".into(), email: "a@b.vn".into(), ..Default::default() });
        assert!(v.contains("\r\nFN:Acme\r\n"), "{v}");
    }

    #[test]
    fn a_900_px_window_has_room_for_form_and_code() {
        assert_eq!(form_width(600.0), Some(326.0));
        assert_eq!(form_width(500.0), None);
        // Wide pages keep the 44% form, within its limits.
        assert_eq!(form_width(2000.0), Some(480.0));
        // The code column never gets narrower than 270 px.
        assert!((596..1400).all(|w| w as f32 - form_width(w as f32).unwrap() >= 270.0));
    }

    #[test]
    fn csv_files_give_names_and_contents() {
        assert_eq!(csv_batch_text("ban 1,https://a.vn/1\r\n\"ban, 2\",\"noi \"\"dung\"\"\"\r\n"), "ban 1\thttps://a.vn/1\nban, 2\tnoi \"dung\"\n");
        assert_eq!(csv_batch_text("a;1\nb;2"), "a\t1\nb\t2\n");
        // One column, a link with a comma, and longer rows stay whole.
        assert_eq!(csv_batch_text("https://a.vn/x,y\nabc\n\n1,2,3\n"), "https://a.vn/x,y\nabc\n1,2,3\n");
        // A line break inside quotes does not make a second code.
        assert_eq!(csv_batch_text("n,\"dong 1\ndong 2\""), "n\tdong 1 dong 2\n");
        assert_eq!(csv_batch_text(""), "");
    }
}

#[cfg(test)]
mod pass14_tests {
    use super::*;

    fn same(f: Filled) {
        assert_eq!(filled_from_payload(&f.payload()), Some(f));
    }

    #[test]
    fn every_form_reads_its_own_codes_back() {
        same(Filled::Contact(Contact { family: "Nguyễn".into(), given: "Văn; An".into(), org: "A, B\\C".into(), title: "CTO".into(), phone: "+84 912".into(), email: "a@b.vn".into(), url: "https://a.vn:8080/x".into(), address: "1 Lê Lợi, Q.1".into(), note: "dòng 1\ndòng 2".into() }));
        same(Filled::Contact(Contact { phone: "0912 345".into(), ..Default::default() }));
        same(Filled::Email(Email { to: "a+x@b.vn,c@d.vn".into(), subject: "Chào & 100%".into(), body: "một\nhai?".into() }));
        same(Filled::Phone(Phone { number: "+84912".into(), message: String::new() }));
        same(Filled::Phone(Phone { number: "0912".into(), message: "a:b\nc".into() }));
        same(Filled::Event(Event { title: "Họp".into(), location: "P1, tầng 2".into(), start: "2025-12-31 09:00".into(), end: "2025-12-31 10:30".into(), all_day: false, note: "x".into() }));
        same(Filled::Event(Event { title: "Lễ".into(), start: "2025-12-30".into(), end: "2026-01-01".into(), all_day: true, ..Default::default() }));
        // One day: the end stays empty.
        same(Filled::Event(Event { title: "Lễ".into(), start: "2025-12-31".into(), all_day: true, ..Default::default() }));
    }

    #[test]
    fn codes_of_other_makers_fill_the_forms() {
        let card = "begin:vcard\nVERSION:3.0\nitem1.TEL;TYPE=WORK:tel:+84 28\nFN:Trần B\nORG:Acme;Sales\nNOTE:mot \n hai\nEND:VCARD";
        let want = Contact { given: "Trần B".into(), org: "Acme, Sales".into(), phone: "+84 28".into(), note: "mot hai".into(), ..Default::default() };
        assert_eq!(filled_from_payload(card), Some(Filled::Contact(want)));
        assert_eq!(filled_from_payload("sms:+8491?body=xin%20ch%C3%A0o"), Some(Filled::Phone(Phone { number: "+8491".into(), message: "xin chào".into() })));
        let cal = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nDTSTART:20251231T090000\r\nSUMMARY:Hop\r\nEND:VEVENT\r\nEND:VCALENDAR";
        assert_eq!(filled_from_payload(cal), Some(Filled::Event(Event { title: "Hop".into(), start: "2025-12-31 09:00".into(), ..Default::default() })));
        // Nothing to fill, another kind, a named time zone or a 2.1 encoding: no form.
        for x in ["", "tel:", "mailto:", "https://a.vn", "Điện", "BEGIN:VCARD\nEND:VCARD", "BEGIN:VEVENT\nEND:VEVENT", "BEGIN:VEVENT\nDTSTART;TZID=Asia/Tokyo:20251231T090000\nEND:VEVENT", "BEGIN:VCARD\nN;ENCODING=QUOTED-PRINTABLE:=C3=A9\nEND:VCARD"] {
            assert_eq!(filled_from_payload(x), None, "{x}");
        }
        assert_eq!(unpct("100% %4 %zz %41é"), "100% %4 %zz Aé");
    }

    #[test]
    fn sloppy_codes_are_not_misread() {
        // Two numbers, or a message after "&", never become one long number.
        for x in ["smsto:0911,0922:hi", "sms:0911;0922?body=hi", "sms:0911&body=call%20113"] {
            assert_eq!(filled_from_payload(x), None, "{x}");
        }
        // A ";" that should have been escaped stays in a text or a link.
        let card = "BEGIN:VCARD\nFN:B\nURL:https://a.vn/x;y=1\nNOTE:a; b\nTEL:tel:113;ext=2\nEND:VCARD";
        let want = Contact { given: "B".into(), url: "https://a.vn/x;y=1".into(), note: "a; b".into(), phone: "113".into(), ..Default::default() };
        assert_eq!(filled_from_payload(card), Some(Filled::Contact(want)));
        // The reminder's text is not the event's, and what follows the reminder still counts.
        let cal = "BEGIN:VEVENT\nDTSTART:20251231T090000\nBEGIN:VALARM\nDESCRIPTION:Reminder\nEND:VALARM\nSUMMARY:Hop\nEND:VEVENT";
        assert_eq!(filled_from_payload(cal), Some(Filled::Event(Event { title: "Hop".into(), start: "2025-12-31 09:00".into(), ..Default::default() })));
    }

    #[test]
    fn modules_are_whole_pixels_and_do_not_shrink_twice() {
        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            for total in [29, 33, 45, 185] {
                let m = module_side(560.0, total, ppp);
                assert!(m * total as f32 <= 560.01);
                let again = module_side(m * total as f32, total, ppp);
                assert!((again - m).abs() < 0.001, "{ppp} {total}: {m} {again}");
            }
        }
        assert_eq!(module_side(560.0, 33, 1.0), 16.0);
        // Under 2 px a module: the full width, not whole pixels.
        assert_eq!(module_side(185.0, 185, 1.0), 1.0);
    }

    #[test]
    fn history_opens_the_form_that_made_the_code() {
        let ctx = egui::Context::default();
        let mut s = State::default();
        let item = |kind, payload: &str| HistoryItem { kind, payload: payload.into(), ecl: Ecl::M, at: 0 };
        s.restore(&ctx, &item(Preset::Phone, "tel:+84912"));
        assert_eq!((s.s.preset, s.phone.number.as_str()), (Preset::Phone, "+84912"));
        // Made as text, or not the same code from the form: stays text.
        s.restore(&ctx, &item(Preset::Text, "tel:113"));
        assert_eq!((s.s.preset, s.text.as_str()), (Preset::Text, "tel:113"));
        s.restore(&ctx, &item(Preset::Email, "mailto:a@b.vn?cc=c@d.vn"));
        assert_eq!((s.s.preset, s.text.as_str()), (Preset::Text, "mailto:a@b.vn?cc=c@d.vn"));
    }

    #[test]
    fn batch_names_hold_no_secrets_and_utf16_lists_are_read() {
        assert_eq!(batch_stem(0, 2, "WIFI:T:WPA;S:Home;P:hunter2;;", true), "001-wifi-t-wpa-s-home");
        assert_eq!(batch_stem(1, 2, "otpauth://totp/x?secret=ABC", true), "qr-002");
        assert_eq!(batch_stem(0, 1, "wifi:S:Home; p:hunter2;;", true), "001-wifi-s-home");
        assert_eq!(batch_stem(0, 1, "a,b,WIFI:S:Home;P:hunter2;;", true), "qr-001");
        assert_eq!(batch_file_text(b"\xFF\xFEa\0\t\0\xe9\0"), "a\té");
        assert_eq!(batch_file_text(b"\xFE\xFF\0a\0\n\0b"), "a\nb");
    }
}
