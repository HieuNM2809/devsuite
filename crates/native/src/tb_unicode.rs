//! Toolbox page "Ký tự" (Unicode): paste text and see every character (glyph, code point,
//! UTF-8 / UTF-16, category, name), find and clean invisible or unusual characters, convert
//! Vietnamese between NFC and NFD or strip its accents, count characters, bytes, words and lines,
//! and look a character up by its code with escapes for many languages.
//!
//! NFC / NFD are done here for the Latin letters (every Vietnamese letter included), from a
//! composition table generated from Unicode's data: no extra crate. Other scripts pass through.

use crate::i18n::{t, tf};
use crate::kit;
use crate::theme::Palette;
use eframe::egui::{self, Color32, RichText, Sense, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

const AMBER: Color32 = Color32::from_rgb(0xd9, 0x8e, 0x1c);
/// Inputs larger than this (bytes) are analysed on a worker thread.
const BIG: usize = 256 * 1024;
/// The marked-up preview shows at most this many chars.
const PREVIEW_CHARS: usize = 20_000;
/// The lookup shows at most this many chars one by one.
const LOOKUP_MAX: usize = 64;
const ROW_H: f32 = 28.0;

// ---- logic begin ----
// Everything from here to "logic end" is plain std Rust: no egui, so it is easy to test.

/// Canonical compositions of the precomposed Latin letters (U+00C0–U+024F, U+1E00–U+1EFF):
/// (first, combining mark, composite). Generated from Unicode's own NFC data, composition
/// exclusions left out. Covers every Vietnamese letter.
const PAIRS: &[(u32, u32, u32)] = &[
    (0x0041, 0x300, 0xC0), (0x0041, 0x301, 0xC1), (0x0041, 0x302, 0xC2), (0x0041, 0x303, 0xC3), (0x0041, 0x308, 0xC4), (0x0041, 0x30A, 0xC5),
    (0x0043, 0x327, 0xC7), (0x0045, 0x300, 0xC8), (0x0045, 0x301, 0xC9), (0x0045, 0x302, 0xCA), (0x0045, 0x308, 0xCB), (0x0049, 0x300, 0xCC),
    (0x0049, 0x301, 0xCD), (0x0049, 0x302, 0xCE), (0x0049, 0x308, 0xCF), (0x004E, 0x303, 0xD1), (0x004F, 0x300, 0xD2), (0x004F, 0x301, 0xD3),
    (0x004F, 0x302, 0xD4), (0x004F, 0x303, 0xD5), (0x004F, 0x308, 0xD6), (0x0055, 0x300, 0xD9), (0x0055, 0x301, 0xDA), (0x0055, 0x302, 0xDB),
    (0x0055, 0x308, 0xDC), (0x0059, 0x301, 0xDD), (0x0061, 0x300, 0xE0), (0x0061, 0x301, 0xE1), (0x0061, 0x302, 0xE2), (0x0061, 0x303, 0xE3),
    (0x0061, 0x308, 0xE4), (0x0061, 0x30A, 0xE5), (0x0063, 0x327, 0xE7), (0x0065, 0x300, 0xE8), (0x0065, 0x301, 0xE9), (0x0065, 0x302, 0xEA),
    (0x0065, 0x308, 0xEB), (0x0069, 0x300, 0xEC), (0x0069, 0x301, 0xED), (0x0069, 0x302, 0xEE), (0x0069, 0x308, 0xEF), (0x006E, 0x303, 0xF1),
    (0x006F, 0x300, 0xF2), (0x006F, 0x301, 0xF3), (0x006F, 0x302, 0xF4), (0x006F, 0x303, 0xF5), (0x006F, 0x308, 0xF6), (0x0075, 0x300, 0xF9),
    (0x0075, 0x301, 0xFA), (0x0075, 0x302, 0xFB), (0x0075, 0x308, 0xFC), (0x0079, 0x301, 0xFD), (0x0079, 0x308, 0xFF), (0x0041, 0x304, 0x100),
    (0x0061, 0x304, 0x101), (0x0041, 0x306, 0x102), (0x0061, 0x306, 0x103), (0x0041, 0x328, 0x104), (0x0061, 0x328, 0x105), (0x0043, 0x301, 0x106),
    (0x0063, 0x301, 0x107), (0x0043, 0x302, 0x108), (0x0063, 0x302, 0x109), (0x0043, 0x307, 0x10A), (0x0063, 0x307, 0x10B), (0x0043, 0x30C, 0x10C),
    (0x0063, 0x30C, 0x10D), (0x0044, 0x30C, 0x10E), (0x0064, 0x30C, 0x10F), (0x0045, 0x304, 0x112), (0x0065, 0x304, 0x113), (0x0045, 0x306, 0x114),
    (0x0065, 0x306, 0x115), (0x0045, 0x307, 0x116), (0x0065, 0x307, 0x117), (0x0045, 0x328, 0x118), (0x0065, 0x328, 0x119), (0x0045, 0x30C, 0x11A),
    (0x0065, 0x30C, 0x11B), (0x0047, 0x302, 0x11C), (0x0067, 0x302, 0x11D), (0x0047, 0x306, 0x11E), (0x0067, 0x306, 0x11F), (0x0047, 0x307, 0x120),
    (0x0067, 0x307, 0x121), (0x0047, 0x327, 0x122), (0x0067, 0x327, 0x123), (0x0048, 0x302, 0x124), (0x0068, 0x302, 0x125), (0x0049, 0x303, 0x128),
    (0x0069, 0x303, 0x129), (0x0049, 0x304, 0x12A), (0x0069, 0x304, 0x12B), (0x0049, 0x306, 0x12C), (0x0069, 0x306, 0x12D), (0x0049, 0x328, 0x12E),
    (0x0069, 0x328, 0x12F), (0x0049, 0x307, 0x130), (0x004A, 0x302, 0x134), (0x006A, 0x302, 0x135), (0x004B, 0x327, 0x136), (0x006B, 0x327, 0x137),
    (0x004C, 0x301, 0x139), (0x006C, 0x301, 0x13A), (0x004C, 0x327, 0x13B), (0x006C, 0x327, 0x13C), (0x004C, 0x30C, 0x13D), (0x006C, 0x30C, 0x13E),
    (0x004E, 0x301, 0x143), (0x006E, 0x301, 0x144), (0x004E, 0x327, 0x145), (0x006E, 0x327, 0x146), (0x004E, 0x30C, 0x147), (0x006E, 0x30C, 0x148),
    (0x004F, 0x304, 0x14C), (0x006F, 0x304, 0x14D), (0x004F, 0x306, 0x14E), (0x006F, 0x306, 0x14F), (0x004F, 0x30B, 0x150), (0x006F, 0x30B, 0x151),
    (0x0052, 0x301, 0x154), (0x0072, 0x301, 0x155), (0x0052, 0x327, 0x156), (0x0072, 0x327, 0x157), (0x0052, 0x30C, 0x158), (0x0072, 0x30C, 0x159),
    (0x0053, 0x301, 0x15A), (0x0073, 0x301, 0x15B), (0x0053, 0x302, 0x15C), (0x0073, 0x302, 0x15D), (0x0053, 0x327, 0x15E), (0x0073, 0x327, 0x15F),
    (0x0053, 0x30C, 0x160), (0x0073, 0x30C, 0x161), (0x0054, 0x327, 0x162), (0x0074, 0x327, 0x163), (0x0054, 0x30C, 0x164), (0x0074, 0x30C, 0x165),
    (0x0055, 0x303, 0x168), (0x0075, 0x303, 0x169), (0x0055, 0x304, 0x16A), (0x0075, 0x304, 0x16B), (0x0055, 0x306, 0x16C), (0x0075, 0x306, 0x16D),
    (0x0055, 0x30A, 0x16E), (0x0075, 0x30A, 0x16F), (0x0055, 0x30B, 0x170), (0x0075, 0x30B, 0x171), (0x0055, 0x328, 0x172), (0x0075, 0x328, 0x173),
    (0x0057, 0x302, 0x174), (0x0077, 0x302, 0x175), (0x0059, 0x302, 0x176), (0x0079, 0x302, 0x177), (0x0059, 0x308, 0x178), (0x005A, 0x301, 0x179),
    (0x007A, 0x301, 0x17A), (0x005A, 0x307, 0x17B), (0x007A, 0x307, 0x17C), (0x005A, 0x30C, 0x17D), (0x007A, 0x30C, 0x17E), (0x004F, 0x31B, 0x1A0),
    (0x006F, 0x31B, 0x1A1), (0x0055, 0x31B, 0x1AF), (0x0075, 0x31B, 0x1B0), (0x0041, 0x30C, 0x1CD), (0x0061, 0x30C, 0x1CE), (0x0049, 0x30C, 0x1CF),
    (0x0069, 0x30C, 0x1D0), (0x004F, 0x30C, 0x1D1), (0x006F, 0x30C, 0x1D2), (0x0055, 0x30C, 0x1D3), (0x0075, 0x30C, 0x1D4), (0x00DC, 0x304, 0x1D5),
    (0x00FC, 0x304, 0x1D6), (0x00DC, 0x301, 0x1D7), (0x00FC, 0x301, 0x1D8), (0x00DC, 0x30C, 0x1D9), (0x00FC, 0x30C, 0x1DA), (0x00DC, 0x300, 0x1DB),
    (0x00FC, 0x300, 0x1DC), (0x00C4, 0x304, 0x1DE), (0x00E4, 0x304, 0x1DF), (0x0226, 0x304, 0x1E0), (0x0227, 0x304, 0x1E1), (0x00C6, 0x304, 0x1E2),
    (0x00E6, 0x304, 0x1E3), (0x0047, 0x30C, 0x1E6), (0x0067, 0x30C, 0x1E7), (0x004B, 0x30C, 0x1E8), (0x006B, 0x30C, 0x1E9), (0x004F, 0x328, 0x1EA),
    (0x006F, 0x328, 0x1EB), (0x01EA, 0x304, 0x1EC), (0x01EB, 0x304, 0x1ED), (0x01B7, 0x30C, 0x1EE), (0x0292, 0x30C, 0x1EF), (0x006A, 0x30C, 0x1F0),
    (0x0047, 0x301, 0x1F4), (0x0067, 0x301, 0x1F5), (0x004E, 0x300, 0x1F8), (0x006E, 0x300, 0x1F9), (0x00C5, 0x301, 0x1FA), (0x00E5, 0x301, 0x1FB),
    (0x00C6, 0x301, 0x1FC), (0x00E6, 0x301, 0x1FD), (0x00D8, 0x301, 0x1FE), (0x00F8, 0x301, 0x1FF), (0x0041, 0x30F, 0x200), (0x0061, 0x30F, 0x201),
    (0x0041, 0x311, 0x202), (0x0061, 0x311, 0x203), (0x0045, 0x30F, 0x204), (0x0065, 0x30F, 0x205), (0x0045, 0x311, 0x206), (0x0065, 0x311, 0x207),
    (0x0049, 0x30F, 0x208), (0x0069, 0x30F, 0x209), (0x0049, 0x311, 0x20A), (0x0069, 0x311, 0x20B), (0x004F, 0x30F, 0x20C), (0x006F, 0x30F, 0x20D),
    (0x004F, 0x311, 0x20E), (0x006F, 0x311, 0x20F), (0x0052, 0x30F, 0x210), (0x0072, 0x30F, 0x211), (0x0052, 0x311, 0x212), (0x0072, 0x311, 0x213),
    (0x0055, 0x30F, 0x214), (0x0075, 0x30F, 0x215), (0x0055, 0x311, 0x216), (0x0075, 0x311, 0x217), (0x0053, 0x326, 0x218), (0x0073, 0x326, 0x219),
    (0x0054, 0x326, 0x21A), (0x0074, 0x326, 0x21B), (0x0048, 0x30C, 0x21E), (0x0068, 0x30C, 0x21F), (0x0041, 0x307, 0x226), (0x0061, 0x307, 0x227),
    (0x0045, 0x327, 0x228), (0x0065, 0x327, 0x229), (0x00D6, 0x304, 0x22A), (0x00F6, 0x304, 0x22B), (0x00D5, 0x304, 0x22C), (0x00F5, 0x304, 0x22D),
    (0x004F, 0x307, 0x22E), (0x006F, 0x307, 0x22F), (0x022E, 0x304, 0x230), (0x022F, 0x304, 0x231), (0x0059, 0x304, 0x232), (0x0079, 0x304, 0x233),
    (0x0041, 0x325, 0x1E00), (0x0061, 0x325, 0x1E01), (0x0042, 0x307, 0x1E02), (0x0062, 0x307, 0x1E03), (0x0042, 0x323, 0x1E04), (0x0062, 0x323, 0x1E05),
    (0x0042, 0x331, 0x1E06), (0x0062, 0x331, 0x1E07), (0x00C7, 0x301, 0x1E08), (0x00E7, 0x301, 0x1E09), (0x0044, 0x307, 0x1E0A), (0x0064, 0x307, 0x1E0B),
    (0x0044, 0x323, 0x1E0C), (0x0064, 0x323, 0x1E0D), (0x0044, 0x331, 0x1E0E), (0x0064, 0x331, 0x1E0F), (0x0044, 0x327, 0x1E10), (0x0064, 0x327, 0x1E11),
    (0x0044, 0x32D, 0x1E12), (0x0064, 0x32D, 0x1E13), (0x0112, 0x300, 0x1E14), (0x0113, 0x300, 0x1E15), (0x0112, 0x301, 0x1E16), (0x0113, 0x301, 0x1E17),
    (0x0045, 0x32D, 0x1E18), (0x0065, 0x32D, 0x1E19), (0x0045, 0x330, 0x1E1A), (0x0065, 0x330, 0x1E1B), (0x0228, 0x306, 0x1E1C), (0x0229, 0x306, 0x1E1D),
    (0x0046, 0x307, 0x1E1E), (0x0066, 0x307, 0x1E1F), (0x0047, 0x304, 0x1E20), (0x0067, 0x304, 0x1E21), (0x0048, 0x307, 0x1E22), (0x0068, 0x307, 0x1E23),
    (0x0048, 0x323, 0x1E24), (0x0068, 0x323, 0x1E25), (0x0048, 0x308, 0x1E26), (0x0068, 0x308, 0x1E27), (0x0048, 0x327, 0x1E28), (0x0068, 0x327, 0x1E29),
    (0x0048, 0x32E, 0x1E2A), (0x0068, 0x32E, 0x1E2B), (0x0049, 0x330, 0x1E2C), (0x0069, 0x330, 0x1E2D), (0x00CF, 0x301, 0x1E2E), (0x00EF, 0x301, 0x1E2F),
    (0x004B, 0x301, 0x1E30), (0x006B, 0x301, 0x1E31), (0x004B, 0x323, 0x1E32), (0x006B, 0x323, 0x1E33), (0x004B, 0x331, 0x1E34), (0x006B, 0x331, 0x1E35),
    (0x004C, 0x323, 0x1E36), (0x006C, 0x323, 0x1E37), (0x1E36, 0x304, 0x1E38), (0x1E37, 0x304, 0x1E39), (0x004C, 0x331, 0x1E3A), (0x006C, 0x331, 0x1E3B),
    (0x004C, 0x32D, 0x1E3C), (0x006C, 0x32D, 0x1E3D), (0x004D, 0x301, 0x1E3E), (0x006D, 0x301, 0x1E3F), (0x004D, 0x307, 0x1E40), (0x006D, 0x307, 0x1E41),
    (0x004D, 0x323, 0x1E42), (0x006D, 0x323, 0x1E43), (0x004E, 0x307, 0x1E44), (0x006E, 0x307, 0x1E45), (0x004E, 0x323, 0x1E46), (0x006E, 0x323, 0x1E47),
    (0x004E, 0x331, 0x1E48), (0x006E, 0x331, 0x1E49), (0x004E, 0x32D, 0x1E4A), (0x006E, 0x32D, 0x1E4B), (0x00D5, 0x301, 0x1E4C), (0x00F5, 0x301, 0x1E4D),
    (0x00D5, 0x308, 0x1E4E), (0x00F5, 0x308, 0x1E4F), (0x014C, 0x300, 0x1E50), (0x014D, 0x300, 0x1E51), (0x014C, 0x301, 0x1E52), (0x014D, 0x301, 0x1E53),
    (0x0050, 0x301, 0x1E54), (0x0070, 0x301, 0x1E55), (0x0050, 0x307, 0x1E56), (0x0070, 0x307, 0x1E57), (0x0052, 0x307, 0x1E58), (0x0072, 0x307, 0x1E59),
    (0x0052, 0x323, 0x1E5A), (0x0072, 0x323, 0x1E5B), (0x1E5A, 0x304, 0x1E5C), (0x1E5B, 0x304, 0x1E5D), (0x0052, 0x331, 0x1E5E), (0x0072, 0x331, 0x1E5F),
    (0x0053, 0x307, 0x1E60), (0x0073, 0x307, 0x1E61), (0x0053, 0x323, 0x1E62), (0x0073, 0x323, 0x1E63), (0x015A, 0x307, 0x1E64), (0x015B, 0x307, 0x1E65),
    (0x0160, 0x307, 0x1E66), (0x0161, 0x307, 0x1E67), (0x1E62, 0x307, 0x1E68), (0x1E63, 0x307, 0x1E69), (0x0054, 0x307, 0x1E6A), (0x0074, 0x307, 0x1E6B),
    (0x0054, 0x323, 0x1E6C), (0x0074, 0x323, 0x1E6D), (0x0054, 0x331, 0x1E6E), (0x0074, 0x331, 0x1E6F), (0x0054, 0x32D, 0x1E70), (0x0074, 0x32D, 0x1E71),
    (0x0055, 0x324, 0x1E72), (0x0075, 0x324, 0x1E73), (0x0055, 0x330, 0x1E74), (0x0075, 0x330, 0x1E75), (0x0055, 0x32D, 0x1E76), (0x0075, 0x32D, 0x1E77),
    (0x0168, 0x301, 0x1E78), (0x0169, 0x301, 0x1E79), (0x016A, 0x308, 0x1E7A), (0x016B, 0x308, 0x1E7B), (0x0056, 0x303, 0x1E7C), (0x0076, 0x303, 0x1E7D),
    (0x0056, 0x323, 0x1E7E), (0x0076, 0x323, 0x1E7F), (0x0057, 0x300, 0x1E80), (0x0077, 0x300, 0x1E81), (0x0057, 0x301, 0x1E82), (0x0077, 0x301, 0x1E83),
    (0x0057, 0x308, 0x1E84), (0x0077, 0x308, 0x1E85), (0x0057, 0x307, 0x1E86), (0x0077, 0x307, 0x1E87), (0x0057, 0x323, 0x1E88), (0x0077, 0x323, 0x1E89),
    (0x0058, 0x307, 0x1E8A), (0x0078, 0x307, 0x1E8B), (0x0058, 0x308, 0x1E8C), (0x0078, 0x308, 0x1E8D), (0x0059, 0x307, 0x1E8E), (0x0079, 0x307, 0x1E8F),
    (0x005A, 0x302, 0x1E90), (0x007A, 0x302, 0x1E91), (0x005A, 0x323, 0x1E92), (0x007A, 0x323, 0x1E93), (0x005A, 0x331, 0x1E94), (0x007A, 0x331, 0x1E95),
    (0x0068, 0x331, 0x1E96), (0x0074, 0x308, 0x1E97), (0x0077, 0x30A, 0x1E98), (0x0079, 0x30A, 0x1E99), (0x017F, 0x307, 0x1E9B), (0x0041, 0x323, 0x1EA0),
    (0x0061, 0x323, 0x1EA1), (0x0041, 0x309, 0x1EA2), (0x0061, 0x309, 0x1EA3), (0x00C2, 0x301, 0x1EA4), (0x00E2, 0x301, 0x1EA5), (0x00C2, 0x300, 0x1EA6),
    (0x00E2, 0x300, 0x1EA7), (0x00C2, 0x309, 0x1EA8), (0x00E2, 0x309, 0x1EA9), (0x00C2, 0x303, 0x1EAA), (0x00E2, 0x303, 0x1EAB), (0x1EA0, 0x302, 0x1EAC),
    (0x1EA1, 0x302, 0x1EAD), (0x0102, 0x301, 0x1EAE), (0x0103, 0x301, 0x1EAF), (0x0102, 0x300, 0x1EB0), (0x0103, 0x300, 0x1EB1), (0x0102, 0x309, 0x1EB2),
    (0x0103, 0x309, 0x1EB3), (0x0102, 0x303, 0x1EB4), (0x0103, 0x303, 0x1EB5), (0x1EA0, 0x306, 0x1EB6), (0x1EA1, 0x306, 0x1EB7), (0x0045, 0x323, 0x1EB8),
    (0x0065, 0x323, 0x1EB9), (0x0045, 0x309, 0x1EBA), (0x0065, 0x309, 0x1EBB), (0x0045, 0x303, 0x1EBC), (0x0065, 0x303, 0x1EBD), (0x00CA, 0x301, 0x1EBE),
    (0x00EA, 0x301, 0x1EBF), (0x00CA, 0x300, 0x1EC0), (0x00EA, 0x300, 0x1EC1), (0x00CA, 0x309, 0x1EC2), (0x00EA, 0x309, 0x1EC3), (0x00CA, 0x303, 0x1EC4),
    (0x00EA, 0x303, 0x1EC5), (0x1EB8, 0x302, 0x1EC6), (0x1EB9, 0x302, 0x1EC7), (0x0049, 0x309, 0x1EC8), (0x0069, 0x309, 0x1EC9), (0x0049, 0x323, 0x1ECA),
    (0x0069, 0x323, 0x1ECB), (0x004F, 0x323, 0x1ECC), (0x006F, 0x323, 0x1ECD), (0x004F, 0x309, 0x1ECE), (0x006F, 0x309, 0x1ECF), (0x00D4, 0x301, 0x1ED0),
    (0x00F4, 0x301, 0x1ED1), (0x00D4, 0x300, 0x1ED2), (0x00F4, 0x300, 0x1ED3), (0x00D4, 0x309, 0x1ED4), (0x00F4, 0x309, 0x1ED5), (0x00D4, 0x303, 0x1ED6),
    (0x00F4, 0x303, 0x1ED7), (0x1ECC, 0x302, 0x1ED8), (0x1ECD, 0x302, 0x1ED9), (0x01A0, 0x301, 0x1EDA), (0x01A1, 0x301, 0x1EDB), (0x01A0, 0x300, 0x1EDC),
    (0x01A1, 0x300, 0x1EDD), (0x01A0, 0x309, 0x1EDE), (0x01A1, 0x309, 0x1EDF), (0x01A0, 0x303, 0x1EE0), (0x01A1, 0x303, 0x1EE1), (0x01A0, 0x323, 0x1EE2),
    (0x01A1, 0x323, 0x1EE3), (0x0055, 0x323, 0x1EE4), (0x0075, 0x323, 0x1EE5), (0x0055, 0x309, 0x1EE6), (0x0075, 0x309, 0x1EE7), (0x01AF, 0x301, 0x1EE8),
    (0x01B0, 0x301, 0x1EE9), (0x01AF, 0x300, 0x1EEA), (0x01B0, 0x300, 0x1EEB), (0x01AF, 0x309, 0x1EEC), (0x01B0, 0x309, 0x1EED), (0x01AF, 0x303, 0x1EEE),
    (0x01B0, 0x303, 0x1EEF), (0x01AF, 0x323, 0x1EF0), (0x01B0, 0x323, 0x1EF1), (0x0059, 0x300, 0x1EF2), (0x0079, 0x300, 0x1EF3), (0x0059, 0x323, 0x1EF4),
    (0x0079, 0x323, 0x1EF5), (0x0059, 0x309, 0x1EF6), (0x0079, 0x309, 0x1EF7), (0x0059, 0x303, 0x1EF8), (0x0079, 0x303, 0x1EF9),
];

struct Tables {
    comp: HashMap<(u32, u32), u32>,
    decomp: HashMap<u32, (u32, u32)>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut comp = HashMap::with_capacity(PAIRS.len());
        let mut decomp = HashMap::with_capacity(PAIRS.len());
        for &(a, m, c) in PAIRS {
            comp.insert((a, m), c);
            decomp.insert(c, (a, m));
        }
        Tables { comp, decomp }
    })
}

/// The canonical combining class of the Combining Diacritical Marks block (U+0300–U+036F), the
/// marks Latin and Vietnamese text uses; 0 (a starter) for everything else.
pub fn ccc(c: char) -> u8 {
    match c as u32 {
        0x0300..=0x0314 => 230,
        0x0315 => 232,
        0x0316..=0x0319 => 220,
        0x031A => 232,
        0x031B => 216,
        0x031C..=0x0320 => 220,
        0x0321..=0x0322 => 202,
        0x0323..=0x0326 => 220,
        0x0327..=0x0328 => 202,
        0x0329..=0x0333 => 220,
        0x0334..=0x0338 => 1,
        0x0339..=0x033C => 220,
        0x033D..=0x0344 => 230,
        0x0345 => 240,
        0x0346 => 230,
        0x0347..=0x0349 => 220,
        0x034A..=0x034C => 230,
        0x034D..=0x034E => 220,
        0x0350..=0x0352 => 230,
        0x0353..=0x0356 => 220,
        0x0357 => 230,
        0x0358 => 232,
        0x0359..=0x035A => 220,
        0x035B => 230,
        0x035C => 233,
        0x035D..=0x035E => 234,
        0x035F => 233,
        0x0360..=0x0361 => 234,
        0x0362 => 233,
        0x0363..=0x036F => 230,
        _ => 0,
    }
}

/// A combining mark (general category M): the common blocks, enough for counting what the eye
/// sees as one character and for stripping accents.
pub fn is_mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C5 | 0x05C7
        | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7..=0x06E8 | 0x06EA..=0x06ED
        | 0x0900..=0x0903 | 0x093A..=0x093C | 0x093E..=0x094F | 0x0951..=0x0957 | 0x0962..=0x0963
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x0EB1 | 0x0EB4..=0x0EBC | 0x0EC8..=0x0ECE
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0x302A..=0x302F | 0x3099..=0x309A | 0xFE20..=0xFE2F)
}

fn decompose_into(c: char, out: &mut Vec<char>) {
    // Singleton marks that NFD replaces (they never come back in NFC).
    match c {
        '\u{340}' => return out.push('\u{300}'),
        '\u{341}' => return out.push('\u{301}'),
        '\u{343}' => return out.push('\u{313}'),
        '\u{344}' => return out.extend(['\u{308}', '\u{301}']),
        _ => {}
    }
    match tables().decomp.get(&(c as u32)) {
        Some(&(a, m)) => {
            decompose_into(char::from_u32(a).unwrap_or(c), out);
            out.push(char::from_u32(m).unwrap_or(c));
        }
        None => out.push(c),
    }
}

/// Puts each run of combining marks in canonical order (stable, by combining class).
fn reorder(v: &mut [char]) {
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 {
            let (a, b) = (ccc(v[j - 1]), ccc(v[j]));
            if b != 0 && a > b {
                v.swap(j - 1, j);
                j -= 1;
            } else {
                break;
            }
        }
    }
}

fn nfd_chars(s: &str) -> Vec<char> {
    let mut v = Vec::with_capacity(s.len());
    for c in s.chars() {
        decompose_into(c, &mut v);
    }
    reorder(&mut v);
    v
}

/// NFD (decomposed: "ệ" is e + U+0323 + U+0302) for Latin and Vietnamese letters; other
/// scripts pass through unchanged.
pub fn to_nfd(s: &str) -> String {
    nfd_chars(s).into_iter().collect()
}

/// NFC (precomposed: "ệ" is the one char U+1EC7), the form the web and most software expect,
/// for Latin and Vietnamese letters; other scripts pass through unchanged.
pub fn to_nfc(s: &str) -> String {
    let d = nfd_chars(s);
    let comp = &tables().comp;
    let mut out: Vec<char> = Vec::with_capacity(d.len());
    let mut starter: Option<usize> = None;
    // The combining class of the last char kept after the starter; None right after it.
    let mut last: Option<u8> = None;
    for c in d {
        let cc = ccc(c);
        if let Some(si) = starter {
            let blocked = last.is_some_and(|l| l == 0 || l >= cc);
            if !blocked {
                if let Some(x) = comp.get(&(out[si] as u32, c as u32)).and_then(|&x| char::from_u32(x)) {
                    out[si] = x;
                    continue;
                }
            }
        }
        if cc == 0 {
            starter = Some(out.len());
            last = None;
        } else {
            last = Some(cc);
        }
        out.push(c);
    }
    out.into_iter().collect()
}

/// Which normalization form a text is in, as far as its Latin letters go.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Form {
    /// Nothing to compose or decompose (plain ASCII, other scripts).
    Plain,
    Nfc,
    Nfd,
    /// Some letters precomposed, some decomposed.
    Mixed,
}

pub fn detect_form(s: &str) -> Form {
    let nfc = to_nfc(s) == s;
    let nfd = to_nfd(s) == s;
    match (nfc, nfd) {
        (true, true) => Form::Plain,
        (true, false) => Form::Nfc,
        (false, true) => Form::Nfd,
        (false, false) => Form::Mixed,
    }
}

/// Removes accents: "Tiếng Việt" gives "Tieng Viet"; `dd` also turns đ/Đ into d/D.
pub fn strip_diacritics(s: &str, dd: bool) -> String {
    let v: String = nfd_chars(s)
        .into_iter()
        .filter(|&c| !(is_mark(c) && (c as u32) < 0x0370 || matches!(c as u32, 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF)))
        .map(|c| match c {
            'đ' if dd => 'd',
            'Đ' if dd => 'D',
            _ => c,
        })
        .collect();
    to_nfc(&v)
}

/// A URL slug: no accents, lowercase, words joined by "-" ("Tiếng Việt!" gives "tieng-viet").
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in strip_diacritics(s, true).chars() {
        if c.is_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.extend(c.to_lowercase());
        } else {
            dash = true;
        }
    }
    out
}

// ----- unusual characters -----

/// Why a character stands out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Odd {
    /// Takes no room: zero-width space, BOM, soft hyphen, word joiner…
    Invisible,
    /// The zero-width joiner, part of emoji sequences.
    Joiner,
    /// Changes the direction of text (LRM, RLM, embeddings, isolates).
    Bidi,
    /// A space that is not U+0020 (no-break, en, em, thin, ideographic…).
    Space,
    /// A line or paragraph break other than CR / LF (U+2028, U+2029, NEL).
    LineSep,
    /// A control char other than tab, CR and LF.
    Control,
    /// U+FFFD: the trace of a decoding error.
    Replacement,
    /// Private use area: only means something with one particular font.
    PrivateUse,
    /// A Cyrillic or Greek letter that looks Latin, next to Latin letters.
    Lookalike,
}

pub const ODD_KINDS: [Odd; 9] = [Odd::Invisible, Odd::Joiner, Odd::Bidi, Odd::Space, Odd::LineSep, Odd::Control, Odd::Replacement, Odd::PrivateUse, Odd::Lookalike];

fn is_invisible(c: char) -> bool {
    matches!(c as u32, 0x200B | 0x200C | 0x2060 | 0xFEFF | 0x00AD | 0x034F | 0x2061..=0x2064 | 0x180E | 0x115F | 0x1160 | 0x3164 | 0xFFA0 | 0x17B4 | 0x17B5)
}

fn is_bidi(c: char) -> bool {
    matches!(c as u32, 0x200E | 0x200F | 0x061C | 0x202A..=0x202E | 0x2066..=0x2069)
}

fn is_odd_space(c: char) -> bool {
    matches!(c as u32, 0x00A0 | 0x1680 | 0x2000..=0x200A | 0x202F | 0x205F | 0x3000)
}

fn is_line_sep(c: char) -> bool {
    matches!(c as u32, 0x2028 | 0x2029 | 0x0085)
}

/// The Latin letter a Cyrillic or Greek letter looks like.
pub fn lookalike(c: char) -> Option<char> {
    Some(match c {
        'А' | 'Α' => 'A',
        'В' | 'Β' => 'B',
        'С' => 'C',
        'Е' | 'Ε' => 'E',
        'Н' | 'Η' => 'H',
        'І' | 'Ι' => 'I',
        'Ј' => 'J',
        'К' | 'Κ' => 'K',
        'М' | 'Μ' => 'M',
        'Ν' => 'N',
        'О' | 'Ο' => 'O',
        'Р' | 'Ρ' => 'P',
        'Ѕ' => 'S',
        'Т' | 'Τ' => 'T',
        'Х' | 'Χ' => 'X',
        'Υ' | 'Ү' => 'Y',
        'Ζ' => 'Z',
        'а' => 'a',
        'с' => 'c',
        'ԁ' => 'd',
        'е' => 'e',
        'һ' => 'h',
        'і' => 'i',
        'ј' => 'j',
        'о' | 'ο' => 'o',
        'р' => 'p',
        'ѕ' => 's',
        'у' => 'y',
        'х' => 'x',
        _ => return None,
    })
}

/// Why `c` stands out, if it does; `prev` and `next` decide the look-alikes (only next to a
/// Latin letter, so Russian or Greek text is not flagged).
pub fn odd(prev: Option<char>, c: char, next: Option<char>) -> Option<Odd> {
    if c == '\u{200D}' {
        Some(Odd::Joiner)
    } else if is_invisible(c) {
        Some(Odd::Invisible)
    } else if is_bidi(c) {
        Some(Odd::Bidi)
    } else if is_odd_space(c) {
        Some(Odd::Space)
    } else if is_line_sep(c) {
        Some(Odd::LineSep)
    } else if c.is_control() && !matches!(c, '\t' | '\n' | '\r') {
        Some(Odd::Control)
    } else if c == '\u{FFFD}' {
        Some(Odd::Replacement)
    } else if is_private_use(c) {
        Some(Odd::PrivateUse)
    } else if lookalike(c).is_some() && (prev.is_some_and(|p| p.is_ascii_alphabetic()) || next.is_some_and(|n| n.is_ascii_alphabetic())) {
        Some(Odd::Lookalike)
    } else {
        None
    }
}

fn is_private_use(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD | 0x100000..=0x10FFFD)
}

/// A short tag for an invisible or unusual char, shown in its place ("NBSP", "ZWSP"…).
pub fn tag(c: char) -> String {
    let s = match c as u32 {
        0x00 => "NUL",
        0x07 => "BEL",
        0x08 => "BS",
        0x09 => "TAB",
        0x0A => "LF",
        0x0B => "VT",
        0x0C => "FF",
        0x0D => "CR",
        0x1B => "ESC",
        0x7F => "DEL",
        0x20 => "SP",
        0x85 => "NEL",
        0xA0 => "NBSP",
        0xAD => "SHY",
        0x034F => "CGJ",
        0x061C => "ALM",
        0x115F | 0x1160 | 0x3164 | 0xFFA0 => "HF",
        0x1680 => "OGSP",
        0x180E => "MVS",
        0x2000 => "NQSP",
        0x2001 => "MQSP",
        0x2002 => "ENSP",
        0x2003 => "EMSP",
        0x2004 => "3/MSP",
        0x2005 => "4/MSP",
        0x2006 => "6/MSP",
        0x2007 => "FSP",
        0x2008 => "PSP",
        0x2009 => "THSP",
        0x200A => "HSP",
        0x200B => "ZWSP",
        0x200C => "ZWNJ",
        0x200D => "ZWJ",
        0x200E => "LRM",
        0x200F => "RLM",
        0x2028 => "LSEP",
        0x2029 => "PSEP",
        0x202A => "LRE",
        0x202B => "RLE",
        0x202C => "PDF",
        0x202D => "LRO",
        0x202E => "RLO",
        0x202F => "NNBSP",
        0x205F => "MMSP",
        0x2060 => "WJ",
        0x2061 => "FA",
        0x2062 => "IT",
        0x2063 => "IS",
        0x2064 => "IP",
        0x2066 => "LRI",
        0x2067 => "RLI",
        0x2068 => "FSI",
        0x2069 => "PDI",
        0x3000 => "IDSP",
        0xFE0E => "VS15",
        0xFE0F => "VS16",
        0xFEFF => "BOM",
        0xFFFD => "FFFD",
        _ => return format!("U+{:04X}", c as u32),
    };
    s.to_string()
}

/// What `clean` changes.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CleanOpts {
    /// Remove zero-width chars, BOM, soft hyphens.
    pub invisible: bool,
    /// Remove the zero-width joiner too (breaks emoji like 👨‍👩‍👧).
    pub joiner: bool,
    /// Remove direction marks and overrides.
    pub bidi: bool,
    /// Unusual spaces become a plain space.
    pub spaces: bool,
    /// U+2028, U+2029 and NEL become a line feed.
    pub line_seps: bool,
    /// Remove control chars other than tab, CR and LF.
    pub controls: bool,
    /// Curly quotes, dashes and "…" become ASCII.
    pub smart: bool,
    /// Cyrillic / Greek look-alikes next to Latin letters become Latin.
    pub lookalikes: bool,
    /// CRLF and CR become LF.
    pub crlf: bool,
    /// Remove spaces and tabs at the end of lines.
    pub trailing: bool,
}

impl Default for CleanOpts {
    fn default() -> Self {
        CleanOpts { invisible: true, joiner: false, bidi: true, spaces: true, line_seps: true, controls: true, smart: false, lookalikes: false, crlf: false, trailing: false }
    }
}

fn smart_ascii(c: char) -> Option<&'static str> {
    Some(match c {
        '“' | '”' | '„' | '‟' | '″' | '«' | '»' => "\"",
        '‘' | '’' | '‚' | '‛' | '′' | '‹' | '›' => "'",
        '‐' | '‑' | '‒' | '–' | '—' | '―' | '−' => "-",
        '…' => "...",
        _ => return None,
    })
}

/// Cleans `s` as `o` says; also gives how many chars were removed or replaced.
pub fn clean(s: &str, o: &CleanOpts) -> (String, usize) {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut n = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let next = chars.get(i + 1).copied();
        i += 1;
        if o.crlf && c == '\r' {
            if next != Some('\n') {
                out.push('\n');
            }
            n += 1;
            continue;
        }
        let rep: Option<&str> = match odd(prev, c, next) {
            Some(Odd::Invisible) if o.invisible => Some(""),
            Some(Odd::Joiner) if o.joiner => Some(""),
            Some(Odd::Bidi) if o.bidi => Some(""),
            Some(Odd::Space) if o.spaces => Some(" "),
            Some(Odd::LineSep) if o.line_seps => Some("\n"),
            Some(Odd::Control) if o.controls => Some(""),
            Some(Odd::Lookalike) if o.lookalikes => {
                out.push(lookalike(c).unwrap_or(c));
                n += 1;
                continue;
            }
            _ if o.smart => smart_ascii(c),
            _ => None,
        };
        match rep {
            Some(r) => {
                out.push_str(r);
                n += 1;
            }
            None => out.push(c),
        }
    }
    if o.trailing {
        let mut t = String::with_capacity(out.len());
        let mut rest = out.as_str();
        loop {
            let (line, br, more) = match rest.find('\n') {
                Some(k) => (&rest[..k], true, &rest[k + 1..]),
                None => (rest, false, ""),
            };
            let (body, cr) = match line.strip_suffix('\r') {
                Some(b) => (b, true),
                None => (line, false),
            };
            let kept = body.trim_end_matches([' ', '\t']);
            n += body[kept.len()..].chars().count();
            t.push_str(kept);
            if cr {
                t.push('\r');
            }
            if !br {
                break;
            }
            t.push('\n');
            rest = more;
        }
        out = t;
    }
    (out, n)
}

// ----- counts -----

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Stats {
    pub chars: usize,
    pub graphemes: usize,
    pub utf8: usize,
    pub utf16: usize,
    pub words: usize,
    pub lines: usize,
    pub non_ascii: usize,
    /// How many chars of each `ODD_KINDS` kind.
    pub odd: [usize; 9],
    /// Precomposed letters (U+1EC7) and combining marks (U+0302).
    pub composed: usize,
    pub marks: usize,
}

impl Stats {
    pub fn odd_total(&self) -> usize {
        self.odd.iter().sum()
    }
    pub fn odd_of(&self, k: Odd) -> usize {
        ODD_KINDS.iter().position(|&x| x == k).map_or(0, |i| self.odd[i])
    }
}

fn is_regional(c: char) -> bool {
    matches!(c as u32, 0x1F1E6..=0x1F1FF)
}

/// Joins the previous char into one visible character (approximately UAX #29).
fn extends(c: char) -> bool {
    is_mark(c) || matches!(c as u32, 0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F)
}

/// How many characters the eye sees: combining marks, variation selectors, skin tones and
/// ZWJ emoji sequences join their base, flag pairs count once, CRLF counts once. An
/// approximation of grapheme clusters without the full Unicode tables.
pub fn grapheme_count(s: &str) -> usize {
    let mut n = 0;
    let mut prev: Option<char> = None;
    let mut ri_run = 0usize;
    for c in s.chars() {
        let joined = match prev {
            None => false,
            Some('\r') => c == '\n',
            Some('\u{200D}') => !c.is_control(),
            Some(_) if c.is_control() => false,
            Some(p) => extends(c) || (is_regional(c) && is_regional(p) && ri_run % 2 == 1),
        };
        ri_run = if is_regional(c) { ri_run + 1 } else { 0 };
        if !joined {
            n += 1;
        }
        prev = Some(c);
    }
    n
}

pub fn line_count(s: &str) -> usize {
    if s.is_empty() {
        return 0;
    }
    let mut n = 1;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                n += 1;
            }
            '\n' | '\u{2028}' | '\u{2029}' | '\u{85}' | '\u{0B}' | '\u{0C}' => n += 1,
            _ => {}
        }
    }
    n
}

pub fn word_count(s: &str) -> usize {
    s.split(|c: char| c.is_whitespace() || is_invisible(c) || is_bidi(c)).filter(|w| w.chars().any(|c| c.is_alphanumeric())).count()
}

pub fn stats(s: &str) -> Stats {
    let chars: Vec<char> = s.chars().collect();
    let mut st = Stats { chars: chars.len(), utf8: s.len(), graphemes: grapheme_count(s), words: word_count(s), lines: line_count(s), ..Default::default() };
    let decomp = &tables().decomp;
    for (i, &c) in chars.iter().enumerate() {
        st.utf16 += c.len_utf16();
        if !c.is_ascii() {
            st.non_ascii += 1;
        }
        if decomp.contains_key(&(c as u32)) {
            st.composed += 1;
        } else if ccc(c) > 0 {
            st.marks += 1;
        }
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        if let Some(k) = odd(prev, c, chars.get(i + 1).copied()) {
            if let Some(j) = ODD_KINDS.iter().position(|&x| x == k) {
                st.odd[j] += 1;
            }
        }
    }
    st
}

// ----- character info -----

pub fn utf8_hex(c: char) -> String {
    let mut b = [0u8; 4];
    c.encode_utf8(&mut b).bytes().map(|x| format!("{x:02X}")).collect::<Vec<_>>().join(" ")
}

pub fn utf16_hex(c: char) -> String {
    let mut b = [0u16; 2];
    c.encode_utf16(&mut b).iter().map(|x| format!("{x:04X}")).collect::<Vec<_>>().join(" ")
}

pub fn ucode(c: char) -> String {
    format!("U+{:04X}", c as u32)
}

/// The general category, guessed from std's char properties and block ranges (the two-letter
/// code: Lu, Ll, Lo, Mn, Nd, No, Zs, Zl, Zp, Cc, Cf, Co, Pc/Pd/Ps/Pe/Po, Sm, Sc, Sk, So).
pub fn category(c: char) -> &'static str {
    let u = c as u32;
    if c.is_control() {
        return "Cc";
    }
    if is_invisible(c) && c != '\u{034F}' || is_bidi(c) || c == '\u{200D}' || matches!(u, 0x0600..=0x0605 | 0x06DD | 0xFFF9..=0xFFFB | 0xE0001 | 0xE0020..=0xE007F) {
        if !matches!(u, 0x115F | 0x1160 | 0x3164 | 0xFFA0) {
            return "Cf";
        }
    }
    if is_mark(c) || c == '\u{034F}' || matches!(u, 0xFE00..=0xFE0F | 0xE0100..=0xE01EF) {
        return "Mn";
    }
    match u {
        0x2028 => return "Zl",
        0x2029 => return "Zp",
        _ => {}
    }
    if c.is_whitespace() {
        return "Zs";
    }
    if is_private_use(c) {
        return "Co";
    }
    if c.is_numeric() {
        return if c.to_digit(10).is_some() || matches!(u, 0x0660..=0x0669 | 0x06F0..=0x06F9 | 0x0966..=0x096F | 0x0E50..=0x0E59 | 0xFF10..=0xFF19) { "Nd" } else { "No" };
    }
    if c.is_uppercase() {
        return "Lu";
    }
    if c.is_lowercase() {
        return "Ll";
    }
    if c.is_alphabetic() {
        return "Lo";
    }
    if c.is_ascii() {
        return match c {
            '_' => "Pc",
            '-' => "Pd",
            '(' | '[' | '{' => "Ps",
            ')' | ']' | '}' => "Pe",
            '$' => "Sc",
            '+' | '<' | '=' | '>' | '|' | '~' => "Sm",
            '^' | '`' => "Sk",
            _ => "Po",
        };
    }
    match u {
        0x00A2..=0x00A5 | 0x20A0..=0x20CF => "Sc",
        0x00AC | 0x00B1 | 0x00D7 | 0x00F7 | 0x2190..=0x2194 | 0x2200..=0x22FF | 0x27C0..=0x27EF | 0x2980..=0x2AFF => "Sm",
        0x00A8 | 0x00AF | 0x00B4 | 0x00B8 | 0x02C2..=0x02C5 | 0x02D2..=0x02DF => "Sk",
        0x00AB | 0x2018 | 0x201C | 0x2039 => "Pi",
        0x00BB | 0x2019 | 0x201D | 0x203A => "Pf",
        0x2010..=0x2015 | 0x2E3A | 0x2E3B | 0x301C | 0xFE58 | 0xFE63 | 0xFF0D => "Pd",
        0x3008 | 0x300A | 0x300C | 0x300E | 0x3010 | 0xFF08 => "Ps",
        0x3009 | 0x300B | 0x300D | 0x300F | 0x3011 | 0xFF09 => "Pe",
        0x00A1 | 0x00A7 | 0x00B6 | 0x00B7 | 0x00BF | 0x2016..=0x2017 | 0x2020..=0x2027 | 0x2030..=0x2038 | 0x203B..=0x205E | 0x3001..=0x3003 | 0xFF01..=0xFF0F => "Po",
        _ => "So",
    }
}

/// (first, last, name) of the Unicode blocks text usually holds.
const BLOCKS: &[(u32, u32, &str)] = &[
    (0x0000, 0x007F, "Basic Latin"),
    (0x0080, 0x00FF, "Latin-1 Supplement"),
    (0x0100, 0x017F, "Latin Extended-A"),
    (0x0180, 0x024F, "Latin Extended-B"),
    (0x0250, 0x02AF, "IPA Extensions"),
    (0x02B0, 0x02FF, "Spacing Modifier Letters"),
    (0x0300, 0x036F, "Combining Diacritical Marks"),
    (0x0370, 0x03FF, "Greek and Coptic"),
    (0x0400, 0x04FF, "Cyrillic"),
    (0x0500, 0x052F, "Cyrillic Supplement"),
    (0x0530, 0x058F, "Armenian"),
    (0x0590, 0x05FF, "Hebrew"),
    (0x0600, 0x06FF, "Arabic"),
    (0x0900, 0x097F, "Devanagari"),
    (0x0E00, 0x0E7F, "Thai"),
    (0x0E80, 0x0EFF, "Lao"),
    (0x10A0, 0x10FF, "Georgian"),
    (0x1100, 0x11FF, "Hangul Jamo"),
    (0x1780, 0x17FF, "Khmer"),
    (0x1AB0, 0x1AFF, "Combining Diacritical Marks Extended"),
    (0x1DC0, 0x1DFF, "Combining Diacritical Marks Supplement"),
    (0x1E00, 0x1EFF, "Latin Extended Additional"),
    (0x1F00, 0x1FFF, "Greek Extended"),
    (0x2000, 0x206F, "General Punctuation"),
    (0x2070, 0x209F, "Superscripts and Subscripts"),
    (0x20A0, 0x20CF, "Currency Symbols"),
    (0x20D0, 0x20FF, "Combining Marks for Symbols"),
    (0x2100, 0x214F, "Letterlike Symbols"),
    (0x2150, 0x218F, "Number Forms"),
    (0x2190, 0x21FF, "Arrows"),
    (0x2200, 0x22FF, "Mathematical Operators"),
    (0x2300, 0x23FF, "Miscellaneous Technical"),
    (0x2400, 0x243F, "Control Pictures"),
    (0x2460, 0x24FF, "Enclosed Alphanumerics"),
    (0x2500, 0x257F, "Box Drawing"),
    (0x2580, 0x259F, "Block Elements"),
    (0x25A0, 0x25FF, "Geometric Shapes"),
    (0x2600, 0x26FF, "Miscellaneous Symbols"),
    (0x2700, 0x27BF, "Dingbats"),
    (0x27C0, 0x2BFF, "Arrows and Mathematical Symbols"),
    (0x2C60, 0x2C7F, "Latin Extended-C"),
    (0x2E00, 0x2E7F, "Supplemental Punctuation"),
    (0x3000, 0x303F, "CJK Symbols and Punctuation"),
    (0x3040, 0x309F, "Hiragana"),
    (0x30A0, 0x30FF, "Katakana"),
    (0x3130, 0x318F, "Hangul Compatibility Jamo"),
    (0x3400, 0x4DBF, "CJK Unified Ideographs Extension A"),
    (0x4E00, 0x9FFF, "CJK Unified Ideographs"),
    (0xA720, 0xA7FF, "Latin Extended-D"),
    (0xAC00, 0xD7AF, "Hangul Syllables"),
    (0xD800, 0xDFFF, "Surrogates"),
    (0xE000, 0xF8FF, "Private Use Area"),
    (0xF900, 0xFAFF, "CJK Compatibility Ideographs"),
    (0xFB00, 0xFB4F, "Alphabetic Presentation Forms"),
    (0xFE00, 0xFE0F, "Variation Selectors"),
    (0xFE20, 0xFE2F, "Combining Half Marks"),
    (0xFE30, 0xFE4F, "CJK Compatibility Forms"),
    (0xFE70, 0xFEFF, "Arabic Presentation Forms-B"),
    (0xFF00, 0xFFEF, "Halfwidth and Fullwidth Forms"),
    (0xFFF0, 0xFFFF, "Specials"),
    (0x1D400, 0x1D7FF, "Mathematical Alphanumeric Symbols"),
    (0x1F000, 0x1F0FF, "Mahjong, Domino and Playing Cards"),
    (0x1F100, 0x1F1FF, "Enclosed Alphanumeric Supplement"),
    (0x1F300, 0x1F5FF, "Miscellaneous Symbols and Pictographs"),
    (0x1F600, 0x1F64F, "Emoticons"),
    (0x1F680, 0x1F6FF, "Transport and Map Symbols"),
    (0x1F900, 0x1F9FF, "Supplemental Symbols and Pictographs"),
    (0x1FA70, 0x1FAFF, "Symbols and Pictographs Extended-A"),
    (0x20000, 0x2FA1F, "CJK Unified Ideographs Extension B–F"),
    (0xE0000, 0xE007F, "Tags"),
    (0xE0100, 0xE01EF, "Variation Selectors Supplement"),
    (0xF0000, 0x10FFFF, "Supplementary Private Use Area"),
];

pub fn block(c: char) -> &'static str {
    let u = c as u32;
    BLOCKS.iter().find(|b| (b.0..=b.1).contains(&u)).map_or("", |b| b.2)
}

const C0: [&str; 32] = [
    "NULL", "START OF HEADING", "START OF TEXT", "END OF TEXT", "END OF TRANSMISSION", "ENQUIRY", "ACKNOWLEDGE", "BELL",
    "BACKSPACE", "CHARACTER TABULATION", "LINE FEED (LF)", "LINE TABULATION", "FORM FEED (FF)", "CARRIAGE RETURN (CR)", "SHIFT OUT", "SHIFT IN",
    "DATA LINK ESCAPE", "DEVICE CONTROL ONE", "DEVICE CONTROL TWO", "DEVICE CONTROL THREE", "DEVICE CONTROL FOUR", "NEGATIVE ACKNOWLEDGE", "SYNCHRONOUS IDLE", "END OF TRANSMISSION BLOCK",
    "CANCEL", "END OF MEDIUM", "SUBSTITUTE", "ESCAPE", "INFORMATION SEPARATOR FOUR", "INFORMATION SEPARATOR THREE", "INFORMATION SEPARATOR TWO", "INFORMATION SEPARATOR ONE",
];

/// ASCII punctuation from U+0020 to U+007E that is not a letter or digit, in order.
const ASCII_P: &[(char, &str)] = &[
    (' ', "SPACE"), ('!', "EXCLAMATION MARK"), ('"', "QUOTATION MARK"), ('#', "NUMBER SIGN"), ('$', "DOLLAR SIGN"), ('%', "PERCENT SIGN"),
    ('&', "AMPERSAND"), ('\'', "APOSTROPHE"), ('(', "LEFT PARENTHESIS"), (')', "RIGHT PARENTHESIS"), ('*', "ASTERISK"), ('+', "PLUS SIGN"),
    (',', "COMMA"), ('-', "HYPHEN-MINUS"), ('.', "FULL STOP"), ('/', "SOLIDUS"), (':', "COLON"), (';', "SEMICOLON"), ('<', "LESS-THAN SIGN"),
    ('=', "EQUALS SIGN"), ('>', "GREATER-THAN SIGN"), ('?', "QUESTION MARK"), ('@', "COMMERCIAL AT"), ('[', "LEFT SQUARE BRACKET"),
    ('\\', "REVERSE SOLIDUS"), (']', "RIGHT SQUARE BRACKET"), ('^', "CIRCUMFLEX ACCENT"), ('_', "LOW LINE"), ('`', "GRAVE ACCENT"),
    ('{', "LEFT CURLY BRACKET"), ('|', "VERTICAL LINE"), ('}', "RIGHT CURLY BRACKET"), ('~', "TILDE"),
];

const KNOWN: &[(u32, &str)] = &[
    (0x007F, "DELETE"),
    (0x0085, "NEXT LINE (NEL)"),
    (0x00A0, "NO-BREAK SPACE"),
    (0x00A9, "COPYRIGHT SIGN"),
    (0x00AB, "LEFT-POINTING DOUBLE ANGLE QUOTATION MARK"),
    (0x00AD, "SOFT HYPHEN"),
    (0x00AE, "REGISTERED SIGN"),
    (0x00B0, "DEGREE SIGN"),
    (0x00B1, "PLUS-MINUS SIGN"),
    (0x00B7, "MIDDLE DOT"),
    (0x00BB, "RIGHT-POINTING DOUBLE ANGLE QUOTATION MARK"),
    (0x00D7, "MULTIPLICATION SIGN"),
    (0x00DF, "LATIN SMALL LETTER SHARP S"),
    (0x00F7, "DIVISION SIGN"),
    (0x0110, "LATIN CAPITAL LETTER D WITH STROKE"),
    (0x0111, "LATIN SMALL LETTER D WITH STROKE"),
    (0x034F, "COMBINING GRAPHEME JOINER"),
    (0x061C, "ARABIC LETTER MARK"),
    (0x1680, "OGHAM SPACE MARK"),
    (0x180E, "MONGOLIAN VOWEL SEPARATOR"),
    (0x2000, "EN QUAD"),
    (0x2001, "EM QUAD"),
    (0x2002, "EN SPACE"),
    (0x2003, "EM SPACE"),
    (0x2004, "THREE-PER-EM SPACE"),
    (0x2005, "FOUR-PER-EM SPACE"),
    (0x2006, "SIX-PER-EM SPACE"),
    (0x2007, "FIGURE SPACE"),
    (0x2008, "PUNCTUATION SPACE"),
    (0x2009, "THIN SPACE"),
    (0x200A, "HAIR SPACE"),
    (0x200B, "ZERO WIDTH SPACE"),
    (0x200C, "ZERO WIDTH NON-JOINER"),
    (0x200D, "ZERO WIDTH JOINER"),
    (0x200E, "LEFT-TO-RIGHT MARK"),
    (0x200F, "RIGHT-TO-LEFT MARK"),
    (0x2010, "HYPHEN"),
    (0x2011, "NON-BREAKING HYPHEN"),
    (0x2012, "FIGURE DASH"),
    (0x2013, "EN DASH"),
    (0x2014, "EM DASH"),
    (0x2015, "HORIZONTAL BAR"),
    (0x2018, "LEFT SINGLE QUOTATION MARK"),
    (0x2019, "RIGHT SINGLE QUOTATION MARK"),
    (0x201A, "SINGLE LOW-9 QUOTATION MARK"),
    (0x201C, "LEFT DOUBLE QUOTATION MARK"),
    (0x201D, "RIGHT DOUBLE QUOTATION MARK"),
    (0x201E, "DOUBLE LOW-9 QUOTATION MARK"),
    (0x2020, "DAGGER"),
    (0x2022, "BULLET"),
    (0x2026, "HORIZONTAL ELLIPSIS"),
    (0x2028, "LINE SEPARATOR"),
    (0x2029, "PARAGRAPH SEPARATOR"),
    (0x202A, "LEFT-TO-RIGHT EMBEDDING"),
    (0x202B, "RIGHT-TO-LEFT EMBEDDING"),
    (0x202C, "POP DIRECTIONAL FORMATTING"),
    (0x202D, "LEFT-TO-RIGHT OVERRIDE"),
    (0x202E, "RIGHT-TO-LEFT OVERRIDE"),
    (0x202F, "NARROW NO-BREAK SPACE"),
    (0x2030, "PER MILLE SIGN"),
    (0x2032, "PRIME"),
    (0x2033, "DOUBLE PRIME"),
    (0x2039, "SINGLE LEFT-POINTING ANGLE QUOTATION MARK"),
    (0x203A, "SINGLE RIGHT-POINTING ANGLE QUOTATION MARK"),
    (0x205F, "MEDIUM MATHEMATICAL SPACE"),
    (0x2060, "WORD JOINER"),
    (0x2061, "FUNCTION APPLICATION"),
    (0x2062, "INVISIBLE TIMES"),
    (0x2063, "INVISIBLE SEPARATOR"),
    (0x2064, "INVISIBLE PLUS"),
    (0x2066, "LEFT-TO-RIGHT ISOLATE"),
    (0x2067, "RIGHT-TO-LEFT ISOLATE"),
    (0x2068, "FIRST STRONG ISOLATE"),
    (0x2069, "POP DIRECTIONAL ISOLATE"),
    (0x20AB, "DONG SIGN"),
    (0x20AC, "EURO SIGN"),
    (0x2122, "TRADE MARK SIGN"),
    (0x2190, "LEFTWARDS ARROW"),
    (0x2192, "RIGHTWARDS ARROW"),
    (0x2212, "MINUS SIGN"),
    (0x25CC, "DOTTED CIRCLE"),
    (0x3000, "IDEOGRAPHIC SPACE"),
    (0x3164, "HANGUL FILLER"),
    (0xFE0E, "VARIATION SELECTOR-15"),
    (0xFE0F, "VARIATION SELECTOR-16"),
    (0xFEFF, "ZERO WIDTH NO-BREAK SPACE (BOM)"),
    (0xFFFC, "OBJECT REPLACEMENT CHARACTER"),
    (0xFFFD, "REPLACEMENT CHARACTER"),
];

const MARK_NAMES: &[(u32, &str)] = &[
    (0x0300, "GRAVE"),
    (0x0301, "ACUTE"),
    (0x0302, "CIRCUMFLEX"),
    (0x0303, "TILDE"),
    (0x0304, "MACRON"),
    (0x0306, "BREVE"),
    (0x0307, "DOT ABOVE"),
    (0x0308, "DIAERESIS"),
    (0x0309, "HOOK ABOVE"),
    (0x030A, "RING ABOVE"),
    (0x030B, "DOUBLE ACUTE"),
    (0x030C, "CARON"),
    (0x030F, "DOUBLE GRAVE"),
    (0x0311, "INVERTED BREVE"),
    (0x031B, "HORN"),
    (0x0323, "DOT BELOW"),
    (0x0324, "DIAERESIS BELOW"),
    (0x0325, "RING BELOW"),
    (0x0326, "COMMA BELOW"),
    (0x0327, "CEDILLA"),
    (0x0328, "OGONEK"),
    (0x032D, "CIRCUMFLEX BELOW"),
    (0x032E, "BREVE BELOW"),
    (0x0330, "TILDE BELOW"),
    (0x0331, "LINE BELOW"),
];

fn mark_name(c: char) -> Option<&'static str> {
    MARK_NAMES.iter().find(|m| m.0 == c as u32).map(|m| m.1)
}

const DIGITS: [&str; 10] = ["ZERO", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE"];

fn ascii_name(c: char) -> Option<String> {
    if c.is_ascii_uppercase() {
        Some(format!("LATIN CAPITAL LETTER {c}"))
    } else if c.is_ascii_lowercase() {
        Some(format!("LATIN SMALL LETTER {}", c.to_ascii_uppercase()))
    } else if c.is_ascii_digit() {
        Some(format!("DIGIT {}", DIGITS[c as usize - '0' as usize]))
    } else if (c as u32) < 0x20 {
        Some(C0[c as usize].to_string())
    } else {
        ASCII_P.iter().find(|p| p.0 == c).map(|p| p.1.to_string())
    }
}

/// The Unicode name of `c` when it is known here: ASCII, the invisible and special chars,
/// common punctuation and every precomposed Latin letter (built from its decomposition, so
/// "ệ" is LATIN SMALL LETTER E WITH CIRCUMFLEX AND DOT BELOW). None for the rest.
pub fn name(c: char) -> Option<String> {
    if let Some(n) = ascii_name(c) {
        return Some(n);
    }
    if let Some(k) = KNOWN.iter().find(|k| k.0 == c as u32) {
        return Some(k.1.to_string());
    }
    if let Some(m) = mark_name(c) {
        let accent = matches!(c as u32, 0x0300..=0x0302);
        return Some(format!("COMBINING {m}{}", if accent { " ACCENT" } else { "" }));
    }
    if (0x80..=0x9F).contains(&(c as u32)) {
        return Some(format!("<control-{:04X}>", c as u32));
    }
    let d = nfd_chars(&c.to_string());
    if d.len() < 2 || !d[0].is_ascii_alphabetic() {
        return None;
    }
    let mut marks: Vec<&str> = Vec::new();
    for &m in &d[1..] {
        marks.push(mark_name(m)?);
    }
    // Vietnamese names put the dot below after the circumflex or breve (ậ, ặ, ệ, ộ).
    if marks.len() == 2 && marks[0] == "DOT BELOW" && matches!(marks[1], "CIRCUMFLEX" | "BREVE") {
        marks.swap(0, 1);
    }
    Some(format!("{} WITH {}", ascii_name(d[0])?, marks.join(" AND ")))
}

// ----- lookup and escapes -----

const ENTITIES: &[(&str, char)] = &[
    ("amp", '&'), ("lt", '<'), ("gt", '>'), ("quot", '"'), ("apos", '\''), ("nbsp", '\u{a0}'), ("shy", '\u{ad}'),
    ("copy", '©'), ("reg", '®'), ("trade", '™'), ("hellip", '…'), ("mdash", '—'), ("ndash", '–'), ("lsquo", '‘'),
    ("rsquo", '’'), ("ldquo", '“'), ("rdquo", '”'), ("laquo", '«'), ("raquo", '»'), ("euro", '€'), ("deg", '°'),
    ("times", '×'), ("divide", '÷'), ("middot", '·'), ("bull", '•'), ("ensp", '\u{2002}'), ("emsp", '\u{2003}'),
    ("thinsp", '\u{2009}'), ("zwsp", '\u{200b}'), ("zwnj", '\u{200c}'), ("zwj", '\u{200d}'), ("lrm", '\u{200e}'), ("rlm", '\u{200f}'),
];

pub fn entity_name(c: char) -> Option<&'static str> {
    ENTITIES.iter().find(|e| e.1 == c && e.0 != "zwsp").map(|e| e.0)
}

fn code_char(v: u32) -> Result<char, String> {
    match v {
        0xD800..=0xDFFF => Err(format!("U+{v:04X} là nửa cặp thay thế UTF-16, không phải một ký tự")),
        _ => char::from_u32(v).ok_or_else(|| format!("U+{v:X} vượt quá U+10FFFF")),
    }
}

fn hex_run(s: &[char], max: usize) -> (u32, usize) {
    let mut v = 0u32;
    let mut n = 0;
    while n < max && n < s.len() {
        match s[n].to_digit(16) {
            Some(d) => {
                v = v.saturating_mul(16).saturating_add(d);
                n += 1;
            }
            None => break,
        }
    }
    (v, n)
}

/// Turns a code typed any common way into the characters it names: "U+1EA1", "1EA1",
/// "&#x1ea1;", "&#7841;", "&nbsp;", "ạ", "\u{1ea1}", "\U0001F600", "😀",
/// "0x1EA1", CSS "\1EA1", URL "%E1%BA%A1" or "\xE1\xBA\xA1" (UTF-8 bytes). Several codes may
/// follow each other or be separated by spaces / commas; any other text counts as itself.
pub fn parse_lookup(input: &str) -> Result<Vec<char>, String> {
    let s = input.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    // Only hex numbers separated by spaces or commas: code points ("1EA1 20AC").
    let toks: Vec<&str> = s.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty()).collect();
    if toks.iter().all(|t| (1..=6).contains(&t.len()) && t.chars().all(|c| c.is_ascii_hexdigit())) {
        return toks.iter().map(|t| code_char(u32::from_str_radix(t, 16).unwrap_or(u32::MAX))).collect();
    }
    let v: Vec<char> = s.chars().collect();
    let mut out: Vec<char> = Vec::new();
    let mut bytes: Vec<u8> = Vec::new();
    let flush = |bytes: &mut Vec<u8>, out: &mut Vec<char>| -> Result<(), String> {
        if !bytes.is_empty() {
            match std::str::from_utf8(bytes) {
                Ok(t) => out.extend(t.chars()),
                // Not UTF-8: each \xHH is a code point (as in Python and JavaScript).
                Err(_) => out.extend(bytes.iter().map(|&b| b as char)),
            }
            bytes.clear();
        }
        Ok(())
    };
    let mut i = 0;
    while i < v.len() {
        let c = v[i];
        let rest = &v[i..];
        let at = |k: usize| rest.get(k).copied().unwrap_or('\0');
        // Percent and \x bytes gather into UTF-8.
        if c == '%' && at(1).is_ascii_hexdigit() && at(2).is_ascii_hexdigit() {
            bytes.push(hex_run(&rest[1..], 2).0 as u8);
            i += 3;
            continue;
        }
        if c == '\\' && (at(1) == 'x' || at(1) == 'X') && at(2).is_ascii_hexdigit() {
            let (b, n) = hex_run(&rest[2..], 2);
            bytes.push(b as u8);
            i += 2 + n;
            continue;
        }
        flush(&mut bytes, &mut out)?;
        if (c == 'U' || c == 'u') && at(1) == '+' && at(2).is_ascii_hexdigit() {
            let (x, n) = hex_run(&rest[2..], 6);
            out.push(code_char(x)?);
            i += 2 + n;
        } else if c == '0' && (at(1) == 'x' || at(1) == 'X') && at(2).is_ascii_hexdigit() {
            let (x, n) = hex_run(&rest[2..], 6);
            out.push(code_char(x)?);
            i += 2 + n;
        } else if c == '&' && at(1) == '#' {
            let (x, n) = if at(2) == 'x' || at(2) == 'X' {
                let (x, n) = hex_run(&rest[3..], 6);
                (x, if n == 0 { 0 } else { n + 3 })
            } else {
                let mut x = 0u32;
                let mut n = 0;
                while let Some(d) = rest.get(2 + n).and_then(|c| c.to_digit(10)) {
                    x = x.saturating_mul(10).saturating_add(d);
                    n += 1;
                }
                (x, if n == 0 { 0 } else { n + 2 })
            };
            if n == 0 {
                out.push(c);
                i += 1;
                continue;
            }
            out.push(code_char(x)?);
            i += n + usize::from(at(n) == ';');
        } else if c == '&' && at(1).is_ascii_alphabetic() {
            let word: String = rest[1..].iter().take_while(|c| c.is_ascii_alphanumeric()).collect();
            match ENTITIES.iter().find(|e| e.0 == word) {
                Some(e) => {
                    out.push(e.1);
                    i += 1 + word.len() + usize::from(at(1 + word.len()) == ';');
                }
                None => {
                    out.push(c);
                    i += 1;
                }
            }
        } else if c == '\\' && at(1) == 'u' && at(2) == '{' {
            let (x, n) = hex_run(&rest[3..], 6);
            if n == 0 || at(3 + n) != '}' {
                return Err("\\u{…} cần 1–6 chữ số hex và dấu }".into());
            }
            out.push(code_char(x)?);
            i += 4 + n;
        } else if c == '\\' && at(1) == 'u' && at(2).is_ascii_hexdigit() {
            let (x, n) = hex_run(&rest[2..], 4);
            if n < 4 {
                return Err("\\u cần đúng 4 chữ số hex".into());
            }
            i += 6;
            if (0xD800..=0xDBFF).contains(&x) {
                // A surrogate pair: 😀.
                let lo = if v.get(i) == Some(&'\\') && v.get(i + 1) == Some(&'u') { hex_run(&v[i + 2..], 4) } else { (0, 0) };
                if lo.1 == 4 && (0xDC00..=0xDFFF).contains(&lo.0) {
                    out.push(code_char(0x10000 + ((x - 0xD800) << 10) + (lo.0 - 0xDC00))?);
                    i += 6;
                    continue;
                }
            }
            out.push(code_char(x)?);
        } else if c == '\\' && at(1) == 'U' && at(2).is_ascii_hexdigit() {
            let (x, n) = hex_run(&rest[2..], 8);
            out.push(code_char(x)?);
            i += 2 + n;
        } else if c == '\\' && at(1).is_ascii_hexdigit() {
            // CSS: \1EA1, optionally ended by one space.
            let (x, n) = hex_run(&rest[1..], 6);
            out.push(code_char(x)?);
            i += 1 + n + usize::from(at(1 + n) == ' ');
        } else if c.is_ascii_hexdigit() && (i == 0 || v[i - 1].is_whitespace() || v[i - 1] == ',') {
            // A bare hex number between separators ("U+41, 42").
            let n = rest.iter().take_while(|c| c.is_ascii_hexdigit()).count();
            if (2..=6).contains(&n) && rest.get(n).is_none_or(|e| e.is_whitespace() || *e == ',') {
                out.push(code_char(hex_run(rest, n).0)?);
                i += n;
            } else {
                out.push(c);
                i += 1;
            }
        } else if c.is_whitespace() || c == ',' {
            i += 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    flush(&mut bytes, &mut out)?;
    Ok(out)
}

/// The ways to write a char in source code and markup.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Esc {
    /// JavaScript, JSON, Java, C#: \uXXXX, astral chars as a surrogate pair.
    Js,
    /// JavaScript ES2015: \u{X}.
    JsBrace,
    /// Rust: \u{X}.
    Rust,
    /// Python, C, C++, Go: \uXXXX or \UXXXXXXXX.
    Python,
    HtmlHex,
    HtmlDec,
    /// Named entity when there is one, else hex.
    HtmlName,
    /// CSS: \1EA1.
    Css,
    /// URL: percent-encoded UTF-8.
    Url,
    Utf8,
    Utf16,
    Unicode,
    Decimal,
}

pub fn escape_char(c: char, e: Esc) -> String {
    let u = c as u32;
    match e {
        Esc::Js => {
            let mut b = [0u16; 2];
            c.encode_utf16(&mut b).iter().map(|x| format!("\\u{x:04X}")).collect()
        }
        Esc::JsBrace => format!("\\u{{{u:X}}}"),
        Esc::Rust => format!("\\u{{{u:x}}}"),
        Esc::Python => {
            if u > 0xFFFF {
                format!("\\U{u:08x}")
            } else {
                format!("\\u{u:04x}")
            }
        }
        Esc::HtmlHex => format!("&#x{u:X};"),
        Esc::HtmlDec => format!("&#{u};"),
        Esc::HtmlName => match entity_name(c) {
            Some(n) => format!("&{n};"),
            None => format!("&#x{u:X};"),
        },
        Esc::Css => format!("\\{u:X}"),
        Esc::Url => {
            let mut b = [0u8; 4];
            c.encode_utf8(&mut b).bytes().map(|x| format!("%{x:02X}")).collect()
        }
        Esc::Utf8 => utf8_hex(c),
        Esc::Utf16 => utf16_hex(c),
        Esc::Unicode => ucode(c),
        Esc::Decimal => u.to_string(),
    }
}

/// Every char of `chars` escaped; the byte and code lists are separated by spaces.
pub fn escape_all(chars: &[char], e: Esc) -> String {
    let sep = if matches!(e, Esc::Utf8 | Esc::Utf16 | Esc::Unicode | Esc::Decimal) { " " } else { "" };
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 {
            out.push_str(sep);
        }
        out.push_str(&escape_char(c, e));
    }
    out
}

/// At most one background job at a time, and only the newest input's result counts.
/// Each job is tagged with the generation of the input it was started for. While a job runs,
/// no other starts: when it finishes and the input changed meanwhile, its result is dropped and
/// the caller starts again with the latest input.
pub struct Newest<R> {
    /// The running job: (generation, slot its result lands in).
    running: Option<(u64, Arc<Mutex<Option<R>>>)>,
}

impl<R: Send + 'static> Newest<R> {
    pub fn new() -> Self {
        Newest { running: None }
    }

    /// A job is in flight (possibly for an outdated input).
    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    /// Takes a finished job's result. It is returned only when it was made for `current`;
    /// a stale result is dropped. Either way a finished job frees the way for the next one.
    pub fn poll(&mut self, current: u64) -> Option<R> {
        let (g, slot) = self.running.as_ref()?;
        let done = slot.lock().ok().and_then(|mut s| s.take())?;
        let g = *g;
        self.running = None;
        (g == current).then_some(done)
    }

    /// Starts `work` on a thread for generation `gen` unless a job is already running
    /// (then returns false: poll again once it is done). `on_done` runs on the thread after the
    /// result is stored (to wake the UI).
    pub fn start(&mut self, gen: u64, work: impl FnOnce() -> R + Send + 'static, on_done: impl FnOnce() + Send + 'static) -> bool {
        if self.running.is_some() {
            return false;
        }
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        std::thread::spawn(move || {
            let r = work();
            if let Ok(mut s) = out.lock() {
                *s = Some(r);
            }
            on_done();
        });
        self.running = Some((gen, slot));
        true
    }
}

impl<R: Send + 'static> Default for Newest<R> {
    fn default() -> Self {
        Self::new()
    }
}
// ---- logic end ----

// ---------- analysis ----------

/// Everything the pages show about one version of the text.
pub struct Analysis {
    pub chars: Vec<char>,
    /// Per char: 0, or 1 + the index of its kind in `ODD_KINDS`.
    pub odd: Vec<u8>,
    pub stats: Stats,
    pub form: Form,
    /// Curly quotes, dashes and "…" (what the "smart → ASCII" option changes).
    pub smart: usize,
    /// CR chars (what the "CRLF → LF" option changes).
    pub cr: usize,
}

impl Analysis {
    pub fn odd_at(&self, i: usize) -> Option<Odd> {
        self.odd.get(i).and_then(|&k| if k == 0 { None } else { ODD_KINDS.get(k as usize - 1).copied() })
    }
}

pub fn analyze(s: &str) -> Analysis {
    let chars: Vec<char> = s.chars().collect();
    let odd = (0..chars.len())
        .map(|i| {
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            odd(prev, chars[i], chars.get(i + 1).copied()).and_then(|k| ODD_KINDS.iter().position(|&x| x == k)).map_or(0, |j| j as u8 + 1)
        })
        .collect();
    let smart = chars.iter().filter(|&&c| smart_ascii(c).is_some()).count();
    let cr = chars.iter().filter(|&&c| c == '\r').count();
    Analysis { stats: stats(s), form: detect_form(s), odd, smart, cr, chars }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
enum Filter {
    #[default]
    All,
    NonAscii,
    Odd,
}

/// One line of the character table: `n` is how many times it occurs when duplicates are merged.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Row {
    pub c: char,
    pub pos: usize,
    pub n: usize,
    pub odd: Option<Odd>,
}

fn build_rows(a: &Analysis, f: Filter, dedup: bool) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut seen: HashMap<char, usize> = HashMap::new();
    for (i, &c) in a.chars.iter().enumerate() {
        let odd = a.odd_at(i);
        let keep = match f {
            Filter::All => true,
            Filter::NonAscii => !c.is_ascii(),
            Filter::Odd => odd.is_some(),
        };
        if !keep {
            continue;
        }
        if dedup {
            if let Some(&k) = seen.get(&c) {
                rows[k].n += 1;
                if rows[k].odd.is_none() {
                    rows[k].odd = odd;
                }
                continue;
            }
            seen.insert(c, rows.len());
        }
        rows.push(Row { c, pos: i, n: 1, odd });
    }
    rows
}

/// The table as tab-separated text, for a spreadsheet.
fn rows_tsv(rows: &[Row], dedup: bool) -> String {
    let mut s = String::from(if dedup { "Char\tCode\tUTF-8\tUTF-16\tCategory\tName\tCount\n" } else { "#\tChar\tCode\tUTF-8\tUTF-16\tCategory\tName\n" });
    for r in rows {
        let shown = if r.odd.is_some() || r.c.is_control() { tag(r.c) } else { r.c.to_string() };
        let nm = name(r.c).unwrap_or_else(|| block(r.c).to_string());
        if dedup {
            s.push_str(&format!("{shown}\t{}\t{}\t{}\t{}\t{nm}\t{}\n", ucode(r.c), utf8_hex(r.c), utf16_hex(r.c), category(r.c), r.n));
        } else {
            s.push_str(&format!("{}\t{shown}\t{}\t{}\t{}\t{}\t{nm}\n", r.pos + 1, ucode(r.c), utf8_hex(r.c), utf16_hex(r.c), category(r.c)));
        }
    }
    s
}

// ---------- options ----------

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
enum Tab {
    #[default]
    Chars,
    Clean,
    Viet,
    Lookup,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
enum VnOut {
    #[default]
    Nfc,
    Nfd,
    Plain,
    Slug,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Debug)]
#[serde(default)]
struct Opts {
    tab: Tab,
    filter: Filter,
    dedup: bool,
    clean: CleanOpts,
    vn: VnOut,
    /// Stripping accents also turns đ into d.
    dd: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { tab: Tab::Chars, filter: Filter::All, dedup: false, clean: CleanOpts::default(), vn: VnOut::Nfc, dd: true }
    }
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-unicode.json")
}

fn load_opts() -> Opts {
    std::fs::read_to_string(saved_path()).ok().and_then(|t| serde_json::from_str::<Opts>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default()
}

fn save_opts(o: &Opts) {
    // A screenshot run never writes the user's settings.
    if std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some() {
        return;
    }
    if let Ok(t) = serde_json::to_string(o) {
        // Temp file + rename: a crash mid-write never leaves a half-written settings file.
        let _ = crate::theme::write_atomic(&saved_path(), &t);
    }
}

const SAMPLE: &str = "Xin chào\u{00A0}thế giới!\u{200B} Tie\u{0302}\u{0301}ng Vie\u{0323}\u{0302}t – “ngoặc kép”\u{FEFF}\nPаypal\u{202E}gnp.exe 👍🏽 🇻🇳 đã sửa\u{00AD}chữa";

const LOOKUP_EXAMPLES: [&str; 5] = ["U+1EA1", "&#x1F600;", "\\u00A0", "%E2%82%AB", "\\u{200B}"];

// ---------- labels ----------

fn cat_label(code: &str) -> &'static str {
    match code {
        "Lu" => t("Chữ hoa"),
        "Ll" => t("Chữ thường"),
        "Lo" => t("Chữ (không hoa/thường)"),
        "Mn" => t("Dấu kết hợp"),
        "Nd" => t("Chữ số"),
        "No" => t("Số khác"),
        "Zs" => t("Khoảng trắng"),
        "Zl" => t("Ngắt dòng"),
        "Zp" => t("Ngắt đoạn"),
        "Cc" => t("Ký tự điều khiển"),
        "Cf" => t("Định dạng (vô hình)"),
        "Co" => t("Vùng dùng riêng"),
        "Pc" | "Pd" | "Ps" | "Pe" | "Pi" | "Pf" | "Po" => t("Dấu câu"),
        "Sm" => t("Ký hiệu toán"),
        "Sc" => t("Ký hiệu tiền tệ"),
        "Sk" => t("Dấu bổ trợ"),
        _ => t("Ký hiệu"),
    }
}

fn odd_label(k: Odd) -> &'static str {
    match k {
        Odd::Invisible => t("Ký tự vô hình"),
        Odd::Joiner => t("Nối vô hình (ZWJ)"),
        Odd::Bidi => t("Dấu đổi hướng chữ"),
        Odd::Space => t("Khoảng trắng lạ"),
        Odd::LineSep => t("Ngắt dòng lạ"),
        Odd::Control => t("Ký tự điều khiển"),
        Odd::Replacement => t("Ký tự lỗi giải mã"),
        Odd::PrivateUse => t("Vùng dùng riêng"),
        Odd::Lookalike => t("Chữ giả Latin"),
    }
}

/// How a char is drawn in the table and the lookup: a tag for what cannot be seen, the char on a
/// dotted circle for a lone combining mark, else the char itself.
enum Glyph {
    Tag(String),
    Text(String),
}

fn glyph(c: char, odd: Option<Odd>) -> Glyph {
    if odd.is_some_and(|k| k != Odd::Lookalike && k != Odd::PrivateUse && k != Odd::Replacement) || c.is_control() || c == ' ' || matches!(c, '\u{FE00}'..='\u{FE0F}') {
        Glyph::Tag(tag(c))
    } else if is_mark(c) {
        Glyph::Text(format!("\u{25CC}{c}"))
    } else {
        Glyph::Text(c.to_string())
    }
}

// ---------- state ----------


pub struct State {
    o: Opts,
    saved_o: Opts,
    input: String,
    /// Bumped on every change of `input`.
    gen: u64,
    an: Option<Arc<Analysis>>,
    an_gen: u64,
    /// The worker analysing a big input; at most one runs, only the newest input's result counts.
    job: Newest<Analysis>,
    rows: Vec<Row>,
    rows_key: (u64, Filter, bool),
    /// The selected table row.
    sel: Option<usize>,
    scroll_y: f32,
    view_h: f32,
    /// The text before the last clean or "use output", for undo.
    undo: Option<String>,
    clean_cache: Option<(u64, CleanOpts, Arc<(String, usize)>)>,
    vn_cache: Option<(u64, VnOut, bool, Arc<String>)>,
    lookup: String,
    lookup_res: Result<Vec<char>, String>,
    lookup_parsed: Option<String>,
    focus_lookup: bool,
}

impl Default for State {
    fn default() -> Self {
        let o = load_opts();
        State {
            saved_o: o.clone(),
            o,
            input: String::new(),
            gen: 1,
            an: None,
            an_gen: 0,
            job: Newest::new(),
            rows: Vec::new(),
            rows_key: (0, Filter::All, false),
            sel: None,
            scroll_y: 0.0,
            view_h: 0.0,
            undo: None,
            clean_cache: None,
            vn_cache: None,
            lookup: String::new(),
            lookup_res: Ok(Vec::new()),
            lookup_parsed: None,
            focus_lookup: false,
        }
    }
}

impl State {
    fn set_input(&mut self, s: String) {
        self.input = s;
        self.changed();
    }

    fn changed(&mut self) {
        self.gen += 1;
        self.sel = None;
    }

    fn busy(&self) -> bool {
        self.an_gen != self.gen && self.job.running()
    }

    /// Brings the analysis up to date: right away for normal text, on a worker for big text.
    fn refresh(&mut self, ctx: &egui::Context) {
        // A finished job counts only if the input has not changed since it started.
        if let Some(a) = self.job.poll(self.gen) {
            self.an = Some(Arc::new(a));
            self.an_gen = self.gen;
        }
        if self.an_gen == self.gen {
            return;
        }
        if self.input.len() < BIG {
            // Cheap: do it now. A stale big job still running is dropped when it finishes.
            self.an = Some(Arc::new(analyze(&self.input)));
            self.an_gen = self.gen;
            return;
        }
        // At most one worker: while one runs (even for older text) wait for it; it repaints
        // when done and the next frame starts again with the latest text.
        let (text, ctx2) = (self.input.clone(), ctx.clone());
        self.job.start(self.gen, move || analyze(&text), move || ctx2.request_repaint());
    }

    fn open_lookup(&mut self, c: char) {
        self.lookup = ucode(c);
        self.o.tab = Tab::Lookup;
        self.focus_lookup = true;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        self.refresh(&ctx);

        kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                let before = self.o.tab;
                kit::seg(ui, p, &mut self.o.tab, &[(Tab::Chars, t("Ký tự")), (Tab::Clean, t("Làm sạch")), (Tab::Viet, t("Tiếng Việt")), (Tab::Lookup, t("Tra mã"))]);
                if self.o.tab == Tab::Lookup && before != Tab::Lookup {
                    self.focus_lookup = true;
                }
                if self.o.tab != Tab::Lookup {
                    kit::tb_sep(ui, p);
                    if kit::btn(ui, p, "note", t("Ví dụ")).on_hover_text(t("Điền một đoạn mẫu có ký tự vô hình, NFD và chữ giả Latin")).clicked() {
                        self.undo = Some(std::mem::take(&mut self.input));
                        self.set_input(SAMPLE.to_string());
                    }
                    if !self.input.is_empty() && kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá văn bản")).clicked() {
                        self.undo = Some(std::mem::take(&mut self.input));
                        self.changed();
                    }
                    if let Some(u) = self.undo.clone() {
                        if kit::btn(ui, p, "history", t("Hoàn tác")).on_hover_text(t("Trả lại văn bản trước lần thay đổi gần nhất")).clicked() {
                            self.undo = None;
                            self.set_input(u);
                        }
                    }
                }
            });
            ui.add_space(3.0);
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.border));

        egui::Frame::new().inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if self.o.tab == Tab::Lookup {
                egui::ScrollArea::vertical().id_salt("tb-uni-lookup").auto_shrink([false, false]).show(ui, |ui| self.lookup_ui(ui, p));
            } else {
                let h = ui.available_height();
                let input_h = (h * if self.o.tab == Tab::Chars { 0.26 } else { 0.3 }).clamp(76.0, 220.0);
                self.input_ui(ui, p, input_h);
                ui.add_space(6.0);
                self.stats_ui(ui, p);
                ui.add_space(8.0);
                match self.o.tab {
                    Tab::Chars => self.chars_ui(ui, p),
                    Tab::Clean => {
                        egui::ScrollArea::vertical().id_salt("tb-uni-clean").auto_shrink([false, false]).show(ui, |ui| self.clean_ui(ui, p));
                    }
                    _ => {
                        egui::ScrollArea::vertical().id_salt("tb-uni-viet").auto_shrink([false, false]).show(ui, |ui| self.viet_ui(ui, p));
                    }
                }
            }
        });

        if self.o != self.saved_o {
            self.saved_o = self.o.clone();
            save_opts(&self.o);
        }
    }

    fn input_ui(&mut self, ui: &mut egui::Ui, p: &Palette, h: f32) {
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("tb-uni-input").max_height(h).min_scrolled_height(h).show(ui, |ui| {
                let r = ui.add(
                    egui::TextEdit::multiline(&mut self.input)
                        .id_salt("tb-uni-input-edit")
                        .font(egui::TextStyle::Monospace)
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .min_size(egui::vec2(0.0, h))
                        .hint_text(t("Dán hoặc gõ văn bản cần soi từng ký tự…")),
                );
                if r.changed() {
                    self.changed();
                }
            });
        });
    }

    fn stats_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(a) = self.an.clone() else { return };
        let s = &a.stats;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            chip(ui, p, &tf(format!("{} ký tự", s.chars)), t("Số điểm mã Unicode (như len() của Python, chars().count() của Rust)"), None);
            chip(ui, p, &tf(format!("{} ký tự hiển thị", s.graphemes)), t("Số ký tự mắt thấy (ước lượng cụm grapheme): chữ + dấu, emoji ghép, cờ… tính là một"), None);
            chip(ui, p, &tf(format!("{} byte UTF-8", s.utf8)), t("Kích thước khi lưu UTF-8"), None);
            chip(ui, p, &tf(format!("{} đơn vị UTF-16", s.utf16)), t("Độ dài trong JavaScript, Java, C# (string.length)"), None);
            chip(ui, p, &tf(format!("{} từ", s.words)), t("Các cụm cách nhau bởi khoảng trắng, có ít nhất một chữ hoặc số"), None);
            chip(ui, p, &tf(format!("{} dòng", s.lines)), t("Tính cả CRLF, CR, LF và U+2028/2029"), None);
            if s.non_ascii > 0 {
                chip(ui, p, &tf(format!("{} ngoài ASCII", s.non_ascii)), t("Ký tự có mã trên U+007F"), None);
            }
            let odd = s.odd_total();
            if odd > 0 && chip(ui, p, &tf(format!("{odd} ký tự bất thường")), t("Bấm để xem và làm sạch"), Some(AMBER)).clicked() {
                self.o.tab = Tab::Clean;
            }
            let form = match a.form {
                Form::Plain => None,
                Form::Nfc => Some(("NFC", kit::GREEN)),
                Form::Nfd => Some(("NFD", AMBER)),
                Form::Mixed => Some((t("NFC + NFD lẫn lộn"), kit::RED)),
            };
            if let Some((f, col)) = form {
                if chip(ui, p, f, t("Dạng chuẩn hoá Unicode: bấm để chuyển đổi"), Some(col)).clicked() {
                    self.o.tab = Tab::Viet;
                }
            }
            if self.busy() {
                ui.add(egui::Spinner::new().size(14.0));
            }
            if kit::icon_btn(ui, p, "copy", t("Sao chép các số đếm")).clicked() {
                let txt = tf(format!(
                    "Ký tự: {}\nKý tự hiển thị: {}\nByte UTF-8: {}\nĐơn vị UTF-16: {}\nTừ: {}\nDòng: {}",
                    s.chars, s.graphemes, s.utf8, s.utf16, s.words, s.lines
                ));
                ui.ctx().copy_text(txt);
                kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép các số đếm"));
            }
        });
    }

    // ----- characters -----

    fn chars_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(a) = self.an.clone() else {
            kit::loading(ui, p, t("Đang phân tích…"));
            return;
        };
        if a.chars.is_empty() {
            let mut sample = false;
            kit::empty_state(ui, p, "search", t("Chưa có văn bản"), t("Dán văn bản ở trên để xem từng ký tự: mã, byte, loại và tên."), |ui| {
                sample = kit::btn(ui, p, "note", t("Dùng đoạn ví dụ")).clicked();
            });
            if sample {
                self.set_input(SAMPLE.to_string());
            }
            return;
        }
        let key = (self.an_gen, self.o.filter, self.o.dedup);
        if key != self.rows_key {
            self.rows = build_rows(&a, self.o.filter, self.o.dedup);
            self.rows_key = key;
            self.sel = None;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            let odd_lbl = tf(format!("Bất thường ({})", a.stats.odd_total()));
            let non_lbl = tf(format!("Ngoài ASCII ({})", a.stats.non_ascii));
            kit::seg(ui, p, &mut self.o.filter, &[(Filter::All, t("Tất cả")), (Filter::NonAscii, non_lbl.as_str()), (Filter::Odd, odd_lbl.as_str())]);
            ui.checkbox(&mut self.o.dedup, t("Gộp trùng lặp")).on_hover_text(t("Mỗi ký tự một dòng, kèm số lần xuất hiện"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "table", t("Sao chép bảng")).on_hover_text(t("Sao chép dạng TSV để dán vào bảng tính")).clicked() {
                    ui.ctx().copy_text(rows_tsv(&self.rows, self.o.dedup));
                    kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {} dòng", self.rows.len())));
                }
                ui.label(RichText::new(tf(format!("{} dòng", self.rows.len()))).size(12.0).color(p.fg3));
            });
        });
        ui.add_space(6.0);
        if self.rows.is_empty() {
            notice(ui, p, "check", t("Không có ký tự nào khớp bộ lọc."), kit::GREEN);
            return;
        }
        self.table_ui(ui, p);
    }

    fn table_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let n = self.rows.len();
        // Arrow keys move the selection while no text field has the focus; Enter looks it up.
        let mut jump = false;
        if ui.memory(|m| m.focused().is_none()) {
            let (down, up, enter, home, end) = ui.input(|i| (i.key_pressed(egui::Key::ArrowDown), i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Home), i.key_pressed(egui::Key::End)));
            let cur = self.sel;
            if down {
                self.sel = Some(cur.map_or(0, |s| (s + 1).min(n - 1)));
            } else if up {
                self.sel = Some(cur.map_or(0, |s| s.saturating_sub(1)));
            } else if home {
                self.sel = Some(0);
            } else if end {
                self.sel = Some(n - 1);
            }
            jump = self.sel != cur;
            if enter {
                if let Some(r) = self.sel.and_then(|s| self.rows.get(s)).copied() {
                    self.open_lookup(r.c);
                    return;
                }
            }
        }
        let w = ui.available_width();
        let cols = Cols::new(w, self.o.dedup);
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(1)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            cols.header(ui, p);
            let mut area = egui::ScrollArea::vertical().id_salt("tb-uni-rows").auto_shrink([false, false]);
            if jump {
                if let Some(s) = self.sel {
                    let top = s as f32 * ROW_H;
                    if top < self.scroll_y {
                        area = area.vertical_scroll_offset(top);
                    } else if top + ROW_H > self.scroll_y + self.view_h {
                        area = area.vertical_scroll_offset(top + ROW_H - self.view_h);
                    }
                }
            }
            let mut action: Option<(usize, RowAction)> = None;
            let out = area.show_rows(ui, ROW_H, n, |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for i in range {
                    let r = self.rows[i];
                    if let Some(act) = cols.row(ui, p, &r, self.sel == Some(i)) {
                        action = Some((i, act));
                    }
                }
            });
            self.scroll_y = out.state.clamped_offset().y;
            self.view_h = out.inner_rect.height();
            if let Some((i, act)) = action {
                let r = self.rows[i];
                let ctx = ui.ctx().clone();
                match act {
                    RowAction::Select => self.sel = Some(i),
                    RowAction::Lookup => self.open_lookup(r.c),
                    RowAction::Copy(s, what) => {
                        self.sel = Some(i);
                        ctx.copy_text(s);
                        kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {what}")));
                    }
                }
            }
        });
    }

    // ----- clean -----

    fn clean_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(a) = self.an.clone() else {
            kit::loading(ui, p, t("Đang phân tích…"));
            return;
        };
        if a.chars.is_empty() {
            let mut sample = false;
            kit::empty_state(ui, p, "eye-off", t("Chưa có văn bản"), t("Dán văn bản để tìm ký tự vô hình, khoảng trắng lạ, dấu đổi hướng chữ… và làm sạch chúng."), |ui| {
                sample = kit::btn(ui, p, "note", t("Dùng đoạn ví dụ")).clicked();
            });
            if sample {
                self.set_input(SAMPLE.to_string());
            }
            return;
        }
        let s = &a.stats;
        card(ui, p, t("Sẽ làm sạch"), |ui| {
            let o = &mut self.o.clean;
            let items: [(&mut bool, &str, &str, usize); 10] = [
                (&mut o.invisible, t("Xoá ký tự vô hình"), "ZWSP, ZWNJ, WJ, BOM, SHY", s.odd_of(Odd::Invisible)),
                (&mut o.bidi, t("Xoá dấu đổi hướng chữ"), "LRM, RLM, LRE…RLO, LRI…PDI", s.odd_of(Odd::Bidi)),
                (&mut o.spaces, t("Khoảng trắng lạ → dấu cách"), "NBSP, EMSP, THSP, IDSP…", s.odd_of(Odd::Space)),
                (&mut o.line_seps, t("Ngắt dòng lạ → xuống dòng"), "U+2028, U+2029, NEL", s.odd_of(Odd::LineSep)),
                (&mut o.controls, t("Xoá ký tự điều khiển"), t("trừ tab, CR, LF"), s.odd_of(Odd::Control)),
                (&mut o.joiner, t("Xoá cả ZWJ"), t("làm vỡ emoji ghép như 👨‍👩‍👧"), s.odd_of(Odd::Joiner)),
                (&mut o.lookalikes, t("Chữ giả Latin → Latin"), t("а, е, о, р, с Kirin/Hy Lạp nằm cạnh chữ Latin"), s.odd_of(Odd::Lookalike)),
                (&mut o.smart, t("Ngoặc, gạch kiểu chữ in → ASCII"), "“ ” ‘ ’ – — …", a.smart),
                (&mut o.crlf, t("CRLF / CR → LF"), t("xuống dòng kiểu Unix"), a.cr),
                (&mut o.trailing, t("Xoá khoảng trắng cuối dòng"), "", 0),
            ];
            for (v, label, help, n) in items {
                ui.horizontal_wrapped(|ui| {
                    ui.set_min_height(24.0);
                    ui.checkbox(v, label);
                    if !help.is_empty() {
                        ui.label(RichText::new(help).size(11.5).color(p.fg3));
                    }
                    if n > 0 {
                        pill(ui, p, &n.to_string(), AMBER);
                    }
                });
            }
        });
        let key_ok = self.clean_cache.as_ref().is_some_and(|c| c.0 == self.an_gen && c.1 == self.o.clean);
        if !key_ok {
            let r = clean(&self.input, &self.o.clean);
            self.clean_cache = Some((self.an_gen, self.o.clean.clone(), Arc::new(r)));
        }
        let res = self.clean_cache.as_ref().map(|c| c.2.clone()).unwrap_or_default();
        ui.add_space(8.0);
        let rest = s.odd_of(Odd::Replacement) + s.odd_of(Odd::PrivateUse);
        if rest > 0 {
            notice(ui, p, "alert", &tf(format!("{rest} ký tự lỗi giải mã (U+FFFD) hoặc vùng dùng riêng không tự sửa được: chữ gốc đã mất hoặc chỉ một phông hiểu được.")), AMBER);
            ui.add_space(8.0);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            let ctx = ui.ctx().clone();
            let changes = res.1;
            let can = changes > 0 && res.0 != self.input;
            if ui.add_enabled(can, kit::primary(t("Làm sạch văn bản"), p).min_size(egui::vec2(0.0, 30.0))).clicked() {
                self.undo = Some(std::mem::take(&mut self.input));
                self.set_input(res.0.clone());
                kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã đổi hoặc xoá {changes} ký tự")));
            }
            if kit::btn(ui, p, "copy", t("Sao chép bản sạch")).clicked() {
                ctx.copy_text(res.0.clone());
                kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép bản sạch"));
            }
            let msg = if can { tf(format!("Sẽ đổi hoặc xoá {changes} ký tự")) } else { t("Không còn gì cần làm sạch theo lựa chọn này").to_string() };
            ui.label(RichText::new(msg).size(12.5).color(if can { p.fg2 } else { kit::GREEN }));
        });
        ui.add_space(10.0);
        card(ui, p, t("Văn bản, ký tự lạ được đánh dấu"), |ui| {
            if a.stats.odd_total() == 0 {
                ui.label(RichText::new(t("Không thấy ký tự vô hình hay bất thường nào.")).color(kit::GREEN));
                ui.add_space(4.0);
            }
            let job = marked_job(&a, p, ui.available_width());
            ui.add(egui::Label::new(job).wrap().selectable(true));
            if a.chars.len() > PREVIEW_CHARS {
                ui.label(RichText::new(tf(format!("… chỉ hiện {PREVIEW_CHARS} ký tự đầu", ))).size(11.5).color(p.fg3));
            }
        });
    }

    // ----- Vietnamese -----

    fn viet_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(a) = self.an.clone() else {
            kit::loading(ui, p, t("Đang phân tích…"));
            return;
        };
        if a.chars.is_empty() {
            let mut sample = false;
            kit::empty_state(ui, p, "vietkey", t("Chưa có văn bản"), t("Dán văn bản tiếng Việt để kiểm tra NFC / NFD, chuyển đổi hoặc bỏ dấu."), |ui| {
                sample = kit::btn(ui, p, "note", t("Dùng đoạn ví dụ")).clicked();
            });
            if sample {
                self.set_input(SAMPLE.to_string());
            }
            return;
        }
        let s = &a.stats;
        let counts = tf(format!("{} chữ dựng sẵn · {} dấu kết hợp rời", s.composed, s.marks));
        match a.form {
            Form::Plain => notice(ui, p, "info", t("Không có chữ có dấu nào cần chuẩn hoá: NFC và NFD giống nhau."), p.fg2),
            Form::Nfc => notice(ui, p, "ok", &tf(format!("Dạng NFC (dựng sẵn): mỗi chữ có dấu là một ký tự, chuẩn của web và Windows. {counts}")), kit::GREEN),
            Form::Nfd => notice(ui, p, "alert", &tf(format!("Dạng NFD (tổ hợp): chữ và dấu là các ký tự riêng, hay gặp khi chép từ macOS hoặc tên tệp. Tìm kiếm, so sánh và sắp xếp có thể sai. {counts}")), AMBER),
            Form::Mixed => notice(ui, p, "alert", &tf(format!("NFC và NFD lẫn lộn: cùng một chữ được mã hoá hai kiểu, tìm \"Việt\" có thể không thấy. Nên chuyển hết về NFC. {counts}")), kit::RED),
        }
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            kit::seg(ui, p, &mut self.o.vn, &[(VnOut::Nfc, "NFC"), (VnOut::Nfd, "NFD"), (VnOut::Plain, t("Bỏ dấu")), (VnOut::Slug, "Slug")]);
            if self.o.vn == VnOut::Plain {
                ui.checkbox(&mut self.o.dd, t("Đổi đ → d"));
            }
            let help = match self.o.vn {
                VnOut::Nfc => t("Dựng sẵn: ệ = U+1EC7"),
                VnOut::Nfd => t("Tổ hợp: ệ = e + U+0323 + U+0302"),
                VnOut::Plain => t("Tiếng Việt → Tieng Viet"),
                VnOut::Slug => t("Tiếng Việt! → tieng-viet (cho URL, tên tệp)"),
            };
            ui.label(RichText::new(help).size(12.0).color(p.fg3));
        });
        ui.add_space(8.0);
        let ok = self.vn_cache.as_ref().is_some_and(|c| c.0 == self.an_gen && c.1 == self.o.vn && c.2 == self.o.dd);
        if !ok {
            let out = match self.o.vn {
                VnOut::Nfc => to_nfc(&self.input),
                VnOut::Nfd => to_nfd(&self.input),
                VnOut::Plain => strip_diacritics(&self.input, self.o.dd),
                VnOut::Slug => slug(&self.input),
            };
            self.vn_cache = Some((self.an_gen, self.o.vn, self.o.dd, Arc::new(out)));
        }
        let out = self.vn_cache.as_ref().map(|c| c.3.clone()).unwrap_or_default();
        let same = *out == self.input;
        let info = tf(format!("{} ký tự · {} byte{}", out.chars().count(), out.len(), if same { t(" · giống bản gốc") } else { "" }));
        let mut use_it = false;
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(RichText::new(t("Kết quả")).family(crate::theme::semibold()).size(13.0));
                ui.label(RichText::new(info).size(11.5).color(p.fg3));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::btn(ui, p, "copy", t("Sao chép")).clicked() {
                        ui.ctx().copy_text(out.to_string());
                        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép kết quả"));
                    }
                    if !same && kit::btn(ui, p, "arrow-up", "").on_hover_text(t("Thay văn bản ở trên bằng kết quả")).clicked() {
                        use_it = true;
                    }
                });
            });
            ui.add_space(4.0);
            let mut ro = out.as_str();
            ui.add(egui::TextEdit::multiline(&mut ro).id_salt("tb-uni-vn-out").font(egui::TextStyle::Monospace).frame(egui::Frame::NONE).desired_width(f32::INFINITY).desired_rows(4));
        });
        if use_it {
            self.undo = Some(std::mem::take(&mut self.input));
            self.set_input(out.to_string());
        }
    }

    // ----- lookup -----

    fn lookup_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let w = (ui.available_width() - 40.0).max(120.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.lookup)
                    .id_salt("tb-uni-lookup-edit")
                    .font(egui::TextStyle::Monospace)
                    .desired_width(w)
                    .min_size(egui::vec2(0.0, 30.0))
                    .hint_text(t("U+1EA1, &#x1ea1;, \\u1ea1, %E1%BA%A1… hoặc dán ký tự")),
            );
            if self.focus_lookup {
                r.request_focus();
                self.focus_lookup = false;
            }
            if !self.lookup.is_empty() && kit::btn(ui, p, "x", "").on_hover_text(t("Xoá")).clicked() {
                self.lookup.clear();
            }
        });
        if self.lookup_parsed.as_deref() != Some(self.lookup.as_str()) {
            self.lookup_res = parse_lookup(&self.lookup);
            self.lookup_parsed = Some(self.lookup.clone());
        }
        ui.add_space(10.0);
        let chars = match &self.lookup_res {
            Err(e) => {
                notice(ui, p, "alert", e, kit::RED);
                return;
            }
            Ok(v) if v.is_empty() => {
                let mut pick = None;
                kit::empty_state(ui, p, "search", t("Tra ký tự theo mã"), t("Gõ mã theo kiểu nào cũng được: U+, HTML, JavaScript, Rust, Python, CSS, URL, hoặc dán chính ký tự."), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        // Centre the examples under the help line.
                        let w: f32 = LOOKUP_EXAMPLES.len() as f32 * 110.0;
                        ui.add_space(((ui.available_width() - w) / 2.0).max(0.0));
                        for ex in LOOKUP_EXAMPLES {
                            if kit::btn(ui, p, "", ex).clicked() {
                                pick = Some(ex);
                            }
                        }
                    });
                });
                if let Some(ex) = pick {
                    self.lookup = ex.to_string();
                }
                return;
            }
            Ok(v) => v.clone(),
        };
        let text: String = chars.iter().collect();
        if chars.len() == 1 {
            self.char_card(ui, p, chars[0]);
        } else {
            card(ui, p, &tf(format!("{} ký tự", chars.len())), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&text).size(26.0));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::btn(ui, p, "copy", t("Sao chép")).clicked() {
                            ctx.copy_text(text.clone());
                            kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép"));
                        }
                    });
                });
                ui.add_space(6.0);
                let mut open = None;
                for &c in chars.iter().take(LOOKUP_MAX) {
                    if mini_row(ui, p, c) {
                        open = Some(c);
                    }
                }
                if chars.len() > LOOKUP_MAX {
                    ui.label(RichText::new(tf(format!("… và {} ký tự nữa", chars.len() - LOOKUP_MAX))).size(11.5).color(p.fg3));
                }
                if let Some(c) = open {
                    self.lookup = ucode(c);
                }
            });
        }
        ui.add_space(10.0);
        ui.label(RichText::new(t("Cách viết trong mã nguồn")).family(crate::theme::semibold()).size(13.0));
        ui.add_space(6.0);
        let mut rows: Vec<(&str, Esc)> = vec![
            ("Unicode", Esc::Unicode),
            ("JavaScript · JSON · Java · C#", Esc::Js),
            ("JavaScript ES6", Esc::JsBrace),
            ("Rust", Esc::Rust),
            ("Python · C/C++ · Go", Esc::Python),
            (t("HTML (hex)"), Esc::HtmlHex),
            (t("HTML (thập phân)"), Esc::HtmlDec),
        ];
        if chars.iter().any(|&c| entity_name(c).is_some()) {
            rows.push((t("HTML (tên thực thể)"), Esc::HtmlName));
        }
        rows.extend([("CSS", Esc::Css), ("URL", Esc::Url), ("UTF-8", Esc::Utf8), ("UTF-16", Esc::Utf16), (t("Thập phân"), Esc::Decimal)]);
        for (label, e) in rows {
            result_row(ui, p, label, &escape_all(&chars, e));
        }
    }

    fn char_card(&mut self, ui: &mut egui::Ui, p: &Palette, c: char) {
        let ctx = ui.ctx().clone();
        let odd = odd(None, c, None);
        let nm = name(c);
        let mut open: Option<char> = None;
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(84.0), Sense::click());
                ui.painter().rect_filled(r, 10.0, p.bg2);
                match glyph(c, odd) {
                    Glyph::Tag(s) => {
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, s, egui::FontId::monospace(15.0), if odd.is_some() { readable(AMBER, p) } else { p.fg2 });
                    }
                    Glyph::Text(s) => {
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, s, egui::FontId::proportional(46.0), p.fg);
                    }
                }
                if resp.on_hover_text(t("Bấm để sao chép ký tự")).clicked() {
                    ctx.copy_text(c.to_string());
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép ký tự"));
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let title = nm.clone().unwrap_or_else(|| block(c).to_string());
                    ui.add(egui::Label::new(RichText::new(title).family(crate::theme::semibold()).size(15.0)).wrap().selectable(true));
                    let cat = category(c);
                    ui.label(RichText::new(format!("{} · {} {} · {}", ucode(c), cat, cat_label(cat), block(c))).size(12.5).color(p.fg2));
                    if let Some(k) = odd {
                        ui.horizontal(|ui| pill(ui, p, odd_label(k), AMBER));
                    }
                    let d = to_nfd(&c.to_string());
                    if d.chars().count() > 1 {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(t("Tách (NFD):")).size(12.5).color(p.fg2));
                            for (i, x) in d.chars().enumerate() {
                                if i > 0 {
                                    ui.label(RichText::new("+").color(p.fg3));
                                }
                                let label = match glyph(x, None) {
                                    Glyph::Tag(s) | Glyph::Text(s) => s,
                                };
                                if ui.add(egui::Button::new(RichText::new(format!("{label}  {}", ucode(x))).size(12.5)).corner_radius(5)).on_hover_text(name(x).unwrap_or_default()).clicked() {
                                    open = Some(x);
                                }
                            }
                        });
                    }
                    if let Some(l) = lookalike(c) {
                        ui.label(RichText::new(tf(format!("Trông giống chữ Latin \"{l}\" ({}) nhưng là chữ khác", ucode(l)))).size(12.5).color(readable(AMBER, p)));
                    }
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if kit::btn(ui, p, "copy", t("Ký tự")).clicked() {
                            ctx.copy_text(c.to_string());
                            kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép ký tự"));
                        }
                        if let Some(n) = &nm {
                            if kit::btn(ui, p, "copy", t("Tên")).clicked() {
                                ctx.copy_text(n.clone());
                                kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép tên"));
                            }
                        }
                        let (prev, next) = (prev_char(c), next_char(c));
                        if let Some(x) = prev {
                            if kit::btn(ui, p, "chevron-left", "").on_hover_text(tf(format!("Ký tự trước: {}", ucode(x)))).clicked() {
                                open = Some(x);
                            }
                        }
                        if let Some(x) = next {
                            if kit::btn(ui, p, "chevron-right", "").on_hover_text(tf(format!("Ký tự sau: {}", ucode(x)))).clicked() {
                                open = Some(x);
                            }
                        }
                    });
                });
            });
        });
        if let Some(x) = open {
            self.lookup = ucode(x);
        }
    }
}

fn prev_char(c: char) -> Option<char> {
    let mut u = (c as u32).checked_sub(1)?;
    if (0xD800..=0xDFFF).contains(&u) {
        u = 0xD7FF;
    }
    char::from_u32(u)
}

fn next_char(c: char) -> Option<char> {
    let mut u = c as u32 + 1;
    if (0xD800..=0xDFFF).contains(&u) {
        u = 0xE000;
    }
    char::from_u32(u)
}

// ---------- table ----------

enum RowAction {
    Select,
    Lookup,
    Copy(String, &'static str),
}

/// Column x offsets of the character table for a width: the narrow it gets, the fewer columns.
struct Cols {
    w: f32,
    idx: Option<f32>,
    glyph: f32,
    code: f32,
    utf8: Option<f32>,
    utf16: Option<f32>,
    cat: Option<f32>,
    name: f32,
    name_w: f32,
    dedup: bool,
}

impl Cols {
    fn new(w: f32, dedup: bool) -> Self {
        let mut x = 10.0;
        let mut take = |on: bool, cw: f32| {
            if on {
                let at = x;
                x += cw;
                Some(at)
            } else {
                None
            }
        };
        let idx = take(w >= 460.0, 56.0);
        let glyph = take(true, 64.0).unwrap_or(0.0);
        let code = take(true, 86.0).unwrap_or(0.0);
        let utf8 = take(w >= 660.0, 100.0);
        let utf16 = take(w >= 800.0, 90.0);
        let cat = take(w >= 380.0, 44.0);
        let name = x;
        Cols { w, idx, glyph, code, utf8, utf16, cat, name, name_w: (w - name - 40.0).max(20.0), dedup }
    }

    fn header(&self, ui: &mut egui::Ui, p: &Palette) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(self.w.min(ui.available_width()), 26.0), Sense::hover());
        let font = egui::FontId::new(11.5, crate::theme::semibold());
        let y = rect.center().y;
        let paint = |x: f32, s: &str| {
            ui.painter().text(egui::pos2(rect.left() + x, y), egui::Align2::LEFT_CENTER, s, font.clone(), p.fg2);
        };
        if let Some(x) = self.idx {
            paint(x, if self.dedup { t("Số lần") } else { "#" });
        }
        paint(self.glyph, t("Ký tự"));
        paint(self.code, t("Mã"));
        if let Some(x) = self.utf8 {
            paint(x, "UTF-8");
        }
        if let Some(x) = self.utf16 {
            paint(x, "UTF-16");
        }
        if let Some(x) = self.cat {
            paint(x, t("Loại"));
        }
        paint(self.name, t("Tên"));
        ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, p.border));
    }

    fn row(&self, ui: &mut egui::Ui, p: &Palette, r: &Row, sel: bool) -> Option<RowAction> {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let (h, _) = kit::anim(ui, &resp);
        let painter = ui.painter().clone();
        if sel {
            painter.rect_filled(rect, 0.0, p.sel);
        } else if h > 0.0 {
            painter.rect_filled(rect, 0.0, p.bg2.gamma_multiply(h));
        }
        if r.odd.is_some() {
            painter.rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())), 0.0, AMBER);
        }
        let y = rect.center().y;
        let at = |x: f32| egui::pos2(rect.left() + x, y);
        let mono = egui::FontId::monospace(12.5);
        if let Some(x) = self.idx {
            let s = if self.dedup { format!("×{}", r.n) } else { (r.pos + 1).to_string() };
            painter.text(at(x), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(12.0), p.fg3);
        }
        match glyph(r.c, r.odd) {
            Glyph::Tag(s) => {
                let col = if r.odd.is_some() { readable(AMBER, p) } else { p.fg2 };
                let g = painter.layout_no_wrap(s, egui::FontId::monospace(10.5), col);
                let br = egui::Rect::from_min_size(at(self.glyph) - Vec2::new(0.0, 9.0), Vec2::new(g.size().x + 10.0, 18.0));
                painter.rect_filled(br, 4.0, if r.odd.is_some() { AMBER.gamma_multiply(if p.dark { 0.22 } else { 0.14 }) } else { p.bg3 });
                painter.galley(br.min + Vec2::new(5.0, (18.0 - g.size().y) / 2.0), g, col);
            }
            Glyph::Text(s) => {
                painter.text(at(self.glyph + 4.0), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(17.0), p.fg);
            }
        }
        painter.text(at(self.code), egui::Align2::LEFT_CENTER, ucode(r.c), mono.clone(), p.fg);
        if let Some(x) = self.utf8 {
            painter.text(at(x), egui::Align2::LEFT_CENTER, utf8_hex(r.c), mono.clone(), p.fg2);
        }
        if let Some(x) = self.utf16 {
            painter.text(at(x), egui::Align2::LEFT_CENTER, utf16_hex(r.c), mono.clone(), p.fg2);
        }
        let cat = category(r.c);
        if let Some(x) = self.cat {
            painter.text(at(x), egui::Align2::LEFT_CENTER, cat, egui::FontId::proportional(12.0), p.fg2);
        }
        let (nm, known) = match name(r.c) {
            Some(n) => (n, true),
            None => (block(r.c).to_string(), false),
        };
        let shown = kit::elide(ui, &nm, self.name_w, 12.0);
        painter.text(at(self.name), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(12.0), if known { p.fg } else { p.fg3 });

        // The copy button at the right end of the row.
        let cr = egui::Rect::from_center_size(egui::pos2(rect.right() - 20.0, y), Vec2::splat(24.0));
        let cb = ui.interact(cr, resp.id.with("copy"), Sense::click());
        if cb.hovered() || resp.hovered() || sel {
            if cb.hovered() {
                painter.rect_filled(cr, 6.0, p.bg3);
            }
            crate::icons::paint(ui, cr, "copy", 14.0, if cb.hovered() { p.fg } else { p.fg3 });
        }
        if cb.on_hover_text(t("Sao chép ký tự")).clicked() {
            return Some(RowAction::Copy(r.c.to_string(), t("ký tự")));
        }
        let mut act = None;
        let tip = match r.odd {
            Some(k) => format!("{} · {} · {}", odd_label(k), cat_label(cat), block(r.c)),
            None => format!("{} · {}", cat_label(cat), block(r.c)),
        };
        let resp = resp.on_hover_text(tip);
        if resp.double_clicked() {
            act = Some(RowAction::Lookup);
        } else if resp.clicked() {
            act = Some(RowAction::Select);
        }
        resp.context_menu(|ui| {
            let items: [(&str, String, &'static str); 4] = [
                (t("Sao chép ký tự"), r.c.to_string(), t("ký tự")),
                (t("Sao chép mã U+"), ucode(r.c), t("mã")),
                (t("Sao chép tên"), nm.clone(), t("tên")),
                (t("Sao chép UTF-8"), utf8_hex(r.c), "UTF-8"),
            ];
            for (label, val, what) in items {
                if ui.button(label).clicked() {
                    act = Some(RowAction::Copy(val, what));
                    ui.close();
                }
            }
            ui.separator();
            if ui.button(t("Tra mã ký tự này")).clicked() {
                act = Some(RowAction::Lookup);
                ui.close();
            }
        });
        act
    }
}

// ---------- widgets ----------

fn readable(c: Color32, p: &Palette) -> Color32 {
    crate::theme::readable(c, p.bg, p.fg, 4.5)
}

/// A small count chip; `color` makes it a clickable warning.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, tip: &str, color: Option<Color32>) -> egui::Response {
    let (fill, fg) = match color {
        Some(c) => (c.gamma_multiply(if p.dark { 0.22 } else { 0.13 }), readable(c, p)),
        None => (p.bg2, p.fg2),
    };
    let r = egui::Frame::new().fill(fill).corner_radius(10).inner_margin(egui::Margin::symmetric(9, 3)).show(ui, |ui| {
        ui.label(RichText::new(text).size(12.0).color(fg));
    });
    let resp = ui.interact(r.response.rect, egui::Id::NULL.with(("tb-uni-chip", text)), if color.is_some() { Sense::click() } else { Sense::hover() });
    if color.is_some() && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(tip)
}

fn notice(ui: &mut egui::Ui, p: &Palette, icon: &str, text: &str, color: Color32) {
    egui::Frame::new().fill(color.gamma_multiply(if p.dark { 0.16 } else { 0.10 })).stroke(Stroke::new(1.0, color.gamma_multiply(0.45))).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            crate::icons::show(ui, icon, 16.0, color);
            let fg = if color == p.fg2 { p.fg2 } else { readable(color, p) };
            ui.add(egui::Label::new(RichText::new(text).color(fg)).wrap());
        });
    });
}

fn pill(ui: &mut egui::Ui, p: &Palette, text: &str, color: Color32) {
    egui::Frame::new().fill(color.gamma_multiply(if p.dark { 0.2 } else { 0.12 })).corner_radius(10).inner_margin(egui::Margin::symmetric(8, 1)).show(ui, |ui| {
        ui.label(RichText::new(text).size(11.5).family(crate::theme::semibold()).color(readable(color, p)));
    });
}

/// A bordered block with a title.
fn card(ui: &mut egui::Ui, p: &Palette, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.0));
        ui.add_space(6.0);
        add(ui);
    });
}

/// A labelled value with a copy button.
fn result_row(ui: &mut egui::Ui, p: &Palette, label: &str, value: &str) {
    let ctx = ui.ctx().clone();
    egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 4)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            let lw = if ui.available_width() > 520.0 { 210.0 } else { 120.0 };
            ui.add_sized([lw, 22.0], egui::Label::new(RichText::new(label).size(12.5).color(p.fg2)).truncate());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                    ctx.copy_text(value.to_string());
                    kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {label}")));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(value).monospace().size(12.5)).wrap().selectable(true));
                });
            });
        });
    });
    ui.add_space(4.0);
}

/// One char of a multi-char lookup; true when clicked (to look it up alone).
fn mini_row(ui: &mut egui::Ui, p: &Palette, c: char) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 26.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    if h > 0.0 {
        ui.painter().rect_filled(rect, 5.0, p.bg2.gamma_multiply(h));
    }
    let y = rect.center().y;
    let odd = odd(None, c, None);
    let s = match glyph(c, odd) {
        Glyph::Tag(s) | Glyph::Text(s) => s,
    };
    ui.painter().text(egui::pos2(rect.left() + 8.0, y), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(15.0), if odd.is_some() { readable(AMBER, p) } else { p.fg });
    ui.painter().text(egui::pos2(rect.left() + 70.0, y), egui::Align2::LEFT_CENTER, ucode(c), egui::FontId::monospace(12.5), p.fg);
    let nm = name(c).unwrap_or_else(|| block(c).to_string());
    let shown = kit::elide(ui, &nm, (rect.width() - 170.0).max(10.0), 12.0);
    ui.painter().text(egui::pos2(rect.left() + 160.0, y), egui::Align2::LEFT_CENTER, shown, egui::FontId::proportional(12.0), p.fg2);
    resp.on_hover_text(t("Bấm để tra riêng ký tự này")).clicked()
}

/// The text with each unusual char drawn as a highlighted tag where it sits.
fn marked_job(a: &Analysis, p: &Palette, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = width;
    let plain = egui::TextFormat { font_id: egui::FontId::monospace(13.0), color: p.fg, ..Default::default() };
    let col = readable(AMBER, p);
    let mark = egui::TextFormat { font_id: egui::FontId::monospace(10.5), color: col, background: AMBER.gamma_multiply(if p.dark { 0.25 } else { 0.16 }), ..Default::default() };
    let look = egui::TextFormat { background: kit::RED.gamma_multiply(if p.dark { 0.3 } else { 0.18 }), ..plain.clone() };
    let mut run = String::new();
    for (i, &c) in a.chars.iter().enumerate().take(PREVIEW_CHARS) {
        match a.odd_at(i) {
            None => run.push(c),
            Some(k) => {
                if !run.is_empty() {
                    job.append(&std::mem::take(&mut run), 0.0, plain.clone());
                }
                match k {
                    Odd::Lookalike | Odd::PrivateUse | Odd::Replacement => job.append(&c.to_string(), 0.0, look.clone()),
                    _ => {
                        job.append(&format!(" {} ", tag(c)), 0.0, mark.clone());
                        if k == Odd::LineSep {
                            run.push('\n');
                        }
                    }
                }
            }
        }
    }
    if !run.is_empty() {
        job.append(&run, 0.0, plain);
    }
    job
}

#[cfg(test)]
mod tests {
    #[test]
    fn newest_job_wins_and_only_one_runs() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc;
        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let mut n: Newest<u64> = Newest::new();
        let (go1, wait1) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let job = |g: u64, wait: mpsc::Receiver<()>| {
            let (live, peak) = (live.clone(), peak.clone());
            move || {
                let now = live.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                let _ = wait.recv();
                live.fetch_sub(1, Ordering::SeqCst);
                g * 10
            }
        };
        let d = done_tx.clone();
        assert!(n.start(1, job(1, wait1), move || d.send(()).unwrap()));
        // The input changes many times while job 1 runs: nothing else starts.
        for g in 2..20 {
            let (_tx, rx) = mpsc::channel::<()>();
            assert!(!n.start(g, job(g, rx), || {}));
            assert!(n.poll(g).is_none());
            assert!(n.running());
        }
        go1.send(()).unwrap();
        done_rx.recv().unwrap();
        // Job 1 finished for stale input 1 while the input is at 19: dropped, way is free.
        assert_eq!(n.poll(19), None);
        assert!(!n.running());
        let (go2, wait2) = mpsc::channel::<()>();
        let d = done_tx.clone();
        assert!(n.start(19, job(19, wait2), move || d.send(()).unwrap()));
        go2.send(()).unwrap();
        done_rx.recv().unwrap();
        assert_eq!(n.poll(19), Some(190));
        assert!(!n.running());
        assert_eq!(peak.load(Ordering::SeqCst), 1);
        // Polling with nothing running is harmless.
        assert_eq!(n.poll(19), None);
    }

    use super::*;

    #[test]
    fn nfc_nfd_vietnamese() {
        let nfc = "Tiếng Việt: ậ ặ ệ ộ ợ ự ỵ Đ thuở";
        let nfd = to_nfd(nfc);
        assert_eq!(nfd.chars().count(), nfc.chars().count() + 19);
        assert_eq!(to_nfc(&nfd), nfc);
        assert_eq!(to_nfd("ậ"), "a\u{323}\u{302}");
        assert_eq!(to_nfd("ợ"), "o\u{31b}\u{323}");
        assert_eq!(to_nfd("ặ"), "a\u{323}\u{306}");
        // Marks in a non-canonical order still compose.
        assert_eq!(to_nfc("a\u{302}\u{323}"), "ậ");
        assert_eq!(to_nfc("e\u{302}\u{301}"), "ế");
        // Every Vietnamese letter round-trips.
        for b in "aăâeêioôơuưyAĂÂEÊIOÔƠUƯY".chars() {
            for tone in ["", "\u{300}", "\u{301}", "\u{309}", "\u{303}", "\u{323}"] {
                let one = to_nfc(&format!("{b}{tone}"));
                assert_eq!(one.chars().count(), 1, "{b}{tone}");
                assert_eq!(to_nfc(&to_nfd(&one)), one);
            }
        }
    }

    #[test]
    fn nfc_leaves_other_text_alone() {
        for s in ["", "abc", "日本語", "👨‍👩‍👧", "Ελληνικά", "x\u{301}"] {
            assert_eq!(to_nfc(s), s);
        }
        // Singletons: U+0341 is canonically U+0301.
        assert_eq!(to_nfd("\u{341}"), "\u{301}");
        assert_eq!(to_nfc("e\u{341}"), "é");
        // A mark of the same class in between blocks composition.
        assert_eq!(to_nfc("a\u{301}\u{301}"), "á\u{301}");
    }

    #[test]
    fn form_detection() {
        assert_eq!(detect_form("hello"), Form::Plain);
        assert_eq!(detect_form("Việt"), Form::Nfc);
        assert_eq!(detect_form(&to_nfd("Việt")), Form::Nfd);
        assert_eq!(detect_form(&format!("Việt {}", to_nfd("Việt"))), Form::Mixed);
    }

    #[test]
    fn strip_and_slug() {
        assert_eq!(strip_diacritics("Tiếng Việt", true), "Tieng Viet");
        assert_eq!(strip_diacritics("ĐẶNG đã", true), "DANG da");
        assert_eq!(strip_diacritics("ĐẶNG đã", false), "ĐANG đa");
        assert_eq!(strip_diacritics(&to_nfd("Nguyễn Thị Ngọc Hưởng"), true), "Nguyen Thi Ngoc Huong");
        assert_eq!(strip_diacritics("Crème brûlée, façade", true), "Creme brulee, facade");
        assert_eq!(slug("  Tiếng Việt — Có dấu!! 2026 "), "tieng-viet-co-dau-2026");
        assert_eq!(slug("!!!"), "");
    }

    #[test]
    fn odd_chars() {
        assert_eq!(odd(None, '\u{200B}', None), Some(Odd::Invisible));
        assert_eq!(odd(None, '\u{FEFF}', None), Some(Odd::Invisible));
        assert_eq!(odd(None, '\u{AD}', None), Some(Odd::Invisible));
        assert_eq!(odd(None, '\u{200D}', None), Some(Odd::Joiner));
        assert_eq!(odd(None, '\u{202E}', None), Some(Odd::Bidi));
        assert_eq!(odd(None, '\u{A0}', None), Some(Odd::Space));
        assert_eq!(odd(None, '\u{2028}', None), Some(Odd::LineSep));
        assert_eq!(odd(None, '\u{7}', None), Some(Odd::Control));
        assert_eq!(odd(None, '\u{FFFD}', None), Some(Odd::Replacement));
        assert_eq!(odd(None, '\u{E000}', None), Some(Odd::PrivateUse));
        for c in ['\t', '\n', '\r', ' ', 'a', 'ệ', '😀'] {
            assert_eq!(odd(None, c, None), None, "{c:?}");
        }
        // A Cyrillic "а" is only suspicious next to Latin letters.
        assert_eq!(odd(Some('P'), 'а', Some('y')), Some(Odd::Lookalike));
        assert_eq!(odd(Some('р'), 'а', Some('з')), None);
        assert_eq!(tag('\u{A0}'), "NBSP");
        assert_eq!(tag('\u{200B}'), "ZWSP");
        assert_eq!(tag('\u{E000}'), "U+E000");
    }

    #[test]
    fn cleaning() {
        let o = CleanOpts::default();
        let s = "a\u{200B}b\u{A0}c\u{202E}d\u{FEFF}e\u{7}f\u{2028}g 👨\u{200D}👩";
        let (out, n) = clean(s, &o);
        assert_eq!(out, "ab c\u{0}d".replace('\u{0}', "") + "ef\ng 👨\u{200D}👩");
        assert_eq!(n, 6);
        let all = CleanOpts { joiner: true, smart: true, lookalikes: true, crlf: true, trailing: true, ..o.clone() };
        let (out, _) = clean("“Pаypal” – ok…  \r\nline\r", &all);
        assert_eq!(out, "\"Paypal\" - ok...\nline\n");
        let (out, n) = clean("x \t\ny  ", &CleanOpts { trailing: true, ..CleanOpts::default() });
        assert_eq!((out.as_str(), n), ("x\ny", 4));
        let (out, n) = clean("plain text", &all);
        assert_eq!((out.as_str(), n), ("plain text", 0));
    }

    #[test]
    fn counting() {
        let s = stats("Tiếng Việt\r\nhai  dòng 👍🏽");
        assert_eq!(s.lines, 2);
        assert_eq!(s.words, 4);
        assert_eq!(s.chars, 24);
        assert_eq!(s.graphemes, 22);
        assert_eq!(s.utf8, "Tiếng Việt\r\nhai  dòng 👍🏽".len());
        assert_eq!(s.utf16, 26);
        assert_eq!(s.composed, 3);
        assert_eq!(grapheme_count("e\u{301}👨\u{200D}👩\u{200D}👧🇻🇳🇺🇸\r\nx"), 6);
        assert_eq!(line_count(""), 0);
        assert_eq!(line_count("a"), 1);
        assert_eq!(line_count("a\n"), 2);
        assert_eq!(line_count("a\rb\nc"), 3);
        assert_eq!(word_count("  — , 1 a\u{200B}b "), 3);
        let st = stats("a\u{200B}\u{A0}b");
        assert_eq!(st.odd_total(), 2);
        assert_eq!(st.odd_of(Odd::Space), 1);
    }

    #[test]
    fn char_info() {
        assert_eq!(utf8_hex('ạ'), "E1 BA A1");
        assert_eq!(utf16_hex('😀'), "D83D DE00");
        assert_eq!(ucode('A'), "U+0041");
        assert_eq!(ucode('😀'), "U+1F600");
        assert_eq!(category('A'), "Lu");
        assert_eq!(category('ệ'), "Ll");
        assert_eq!(category('5'), "Nd");
        assert_eq!(category('\u{301}'), "Mn");
        assert_eq!(category('\u{200B}'), "Cf");
        assert_eq!(category('\u{A0}'), "Zs");
        assert_eq!(category('\n'), "Cc");
        assert_eq!(category('€'), "Sc");
        assert_eq!(category('('), "Ps");
        assert_eq!(category('漢'), "Lo");
        assert_eq!(name('A').as_deref(), Some("LATIN CAPITAL LETTER A"));
        assert_eq!(name('7').as_deref(), Some("DIGIT SEVEN"));
        assert_eq!(name('\t').as_deref(), Some("CHARACTER TABULATION"));
        assert_eq!(name('\u{A0}').as_deref(), Some("NO-BREAK SPACE"));
        assert_eq!(name('ậ').as_deref(), Some("LATIN SMALL LETTER A WITH CIRCUMFLEX AND DOT BELOW"));
        assert_eq!(name('Ợ').as_deref(), Some("LATIN CAPITAL LETTER O WITH HORN AND DOT BELOW"));
        assert_eq!(name('ể').as_deref(), Some("LATIN SMALL LETTER E WITH CIRCUMFLEX AND HOOK ABOVE"));
        assert_eq!(name('\u{301}').as_deref(), Some("COMBINING ACUTE ACCENT"));
        assert_eq!(name('\u{309}').as_deref(), Some("COMBINING HOOK ABOVE"));
        assert_eq!(name('漢'), None);
        assert_eq!(block('漢'), "CJK Unified Ideographs");
        assert_eq!(block('ạ'), "Latin Extended Additional");
        assert_eq!(block('😀'), "Emoticons");
    }

    #[test]
    fn lookup_parsing() {
        let a = Ok(vec!['ạ']);
        for s in ["U+1EA1", "u+1ea1", "1EA1", "&#x1ea1;", "&#7841;", "&#7841", "\\u1ea1", "\\u{1EA1}", "\\U00001EA1", "0x1EA1", "\\1EA1", "%E1%BA%A1", "\\xE1\\xBA\\xA1", "ạ", "  U+1EA1  "] {
            assert_eq!(parse_lookup(s), a, "{s}");
        }
        assert_eq!(parse_lookup("\\uD83D\\uDE00"), Ok(vec!['😀']));
        assert_eq!(parse_lookup("U+41 U+42, 43"), Ok(vec!['A', 'B', 'C']));
        assert_eq!(parse_lookup("41 42"), Ok(vec!['A', 'B']));
        assert_eq!(parse_lookup("&nbsp;&amp;"), Ok(vec!['\u{A0}', '&']));
        assert_eq!(parse_lookup("\\xE9"), Ok(vec!['é']));
        assert_eq!(parse_lookup(""), Ok(vec![]));
        assert_eq!(parse_lookup("hi!"), Ok(vec!['h', 'i', '!']));
        assert!(parse_lookup("U+D800").is_err());
        assert!(parse_lookup("U+110000").is_err());
        assert!(parse_lookup("\\u12").is_err());
        assert!(parse_lookup("\\u{1EA1").is_err());
    }

    #[test]
    fn escapes() {
        let s = ['ạ'];
        assert_eq!(escape_all(&s, Esc::Js), "\\u1EA1");
        assert_eq!(escape_all(&s, Esc::JsBrace), "\\u{1EA1}");
        assert_eq!(escape_all(&s, Esc::Rust), "\\u{1ea1}");
        assert_eq!(escape_all(&s, Esc::Python), "\\u1ea1");
        assert_eq!(escape_all(&s, Esc::HtmlHex), "&#x1EA1;");
        assert_eq!(escape_all(&s, Esc::HtmlDec), "&#7841;");
        assert_eq!(escape_all(&s, Esc::Css), "\\1EA1");
        assert_eq!(escape_all(&s, Esc::Url), "%E1%BA%A1");
        let e = ['😀'];
        assert_eq!(escape_all(&e, Esc::Js), "\\uD83D\\uDE00");
        assert_eq!(escape_all(&e, Esc::Python), "\\U0001f600");
        assert_eq!(escape_all(&e, Esc::Url), "%F0%9F%98%80");
        assert_eq!(escape_all(&['\u{A0}', 'x'], Esc::HtmlName), "&nbsp;&#x78;");
        assert_eq!(escape_all(&['A', 'B'], Esc::Unicode), "U+0041 U+0042");
        assert_eq!(escape_all(&['A', 'B'], Esc::Decimal), "65 66");
        // Every escape reads back as the same chars.
        let v: Vec<char> = "aạ😀\u{A0}".chars().collect();
        for e in [Esc::Js, Esc::JsBrace, Esc::Rust, Esc::Python, Esc::HtmlHex, Esc::HtmlDec, Esc::HtmlName, Esc::Css, Esc::Url, Esc::Unicode] {
            assert_eq!(parse_lookup(&escape_all(&v, e)), Ok(v.clone()), "{e:?}");
        }
    }

    #[test]
    fn analysis_rows() {
        let a = analyze("aa\u{A0}ạa");
        assert_eq!(a.odd_at(2), Some(Odd::Space));
        let all = build_rows(&a, Filter::All, false);
        assert_eq!(all.len(), 5);
        let d = build_rows(&a, Filter::All, true);
        assert_eq!(d.iter().map(|r| (r.c, r.n)).collect::<Vec<_>>(), vec![('a', 3), ('\u{A0}', 1), ('ạ', 1)]);
        assert_eq!(build_rows(&a, Filter::NonAscii, false).len(), 2);
        let odd = build_rows(&a, Filter::Odd, false);
        assert_eq!((odd.len(), odd[0].pos), (1, 2));
        let tsv = rows_tsv(&d, true);
        assert!(tsv.lines().nth(2).unwrap().starts_with("NBSP\tU+00A0\tC2 A0\t00A0\tZs\tNO-BREAK SPACE\t1"));
        assert_eq!(analyze("“x”—\r\n").smart, 3);
    }

    #[test]
    fn sample_has_every_feature() {
        let a = analyze(SAMPLE);
        assert_eq!(a.form, Form::Mixed);
        for k in [Odd::Invisible, Odd::Space, Odd::Bidi, Odd::Lookalike] {
            assert!(a.stats.odd_of(k) > 0, "{k:?}");
        }
    }

    #[test]
    fn neighbours_skip_surrogates() {
        assert_eq!(next_char('\u{D7FF}'), Some('\u{E000}'));
        assert_eq!(prev_char('\u{E000}'), Some('\u{D7FF}'));
        assert_eq!(prev_char('\0'), None);
        assert_eq!(next_char('\u{10FFFF}'), None);
    }

    #[test]
    fn opts_roundtrip() {
        let o = Opts { tab: Tab::Viet, dedup: true, ..Opts::default() };
        let back: Opts = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
        let old: Opts = serde_json::from_str("{\"tab\":\"Lookup\"}").unwrap();
        assert_eq!(old.tab, Tab::Lookup);
        assert!(old.clean.invisible);
    }
}
