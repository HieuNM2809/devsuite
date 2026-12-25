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
/// The lookup's escape rows show at most this many chars of their value (copy gives all).
const ESC_SHOWN: usize = 400;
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

/// Puts each run of combining marks in canonical order (stable, by combining class). Each run is
/// sorted on its own: an insertion sort over a long run of mixed marks (pasted "zalgo" text)
/// took quadratic time and froze the page.
fn reorder(v: &mut [char]) {
    let mut i = 0;
    while i < v.len() {
        if ccc(v[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < v.len() && ccc(v[i]) != 0 {
            i += 1;
        }
        if i - start > 1 {
            v[start..i].sort_by_key(|&c| ccc(c));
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
    matches!(c as u32, 0x200B | 0x200C | 0x2060 | 0xFEFF | 0x00AD | 0x034F | 0x2061..=0x2064 | 0x180E | 0x115F | 0x1160 | 0x3164 | 0xFFA0 | 0x17B4 | 0x17B5
        | 0x206A..=0x206F | 0xFFF9..=0xFFFB | 0xE0001)
}

/// A tag character: an invisible copy of an ASCII one. Only flags like England's use them; anywhere
/// else they hide text.
fn is_tag_char(c: char) -> bool {
    matches!(c as u32, 0xE0020..=0xE007F)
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

/// `odd` for every char of a text. A run of look-alikes touching Latin text is fake as a whole: in
/// "раураl" only the letter beside the "l" was, and cleaning left the other four. Not when the run
/// also touches a letter of another script ("xМосква"): that is a real word glued to Latin.
pub fn odds(chars: &[char]) -> Vec<Option<Odd>> {
    let mut v: Vec<Option<Odd>> = (0..chars.len()).map(|i| odd(if i > 0 { Some(chars[i - 1]) } else { None }, chars[i], chars.get(i + 1).copied())).collect();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        while i < chars.len() && lookalike(chars[i]).is_some() {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        let sides = [start.checked_sub(1).map(|k| chars[k]), chars.get(i).copied()].map(|c| c.and_then(script_of));
        if sides.contains(&Some("Latin")) && !sides.iter().flatten().any(|s| *s != "Latin") {
            v[start..i].fill(Some(Odd::Lookalike));
        }
    }
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        while i < chars.len() && is_tag_char(chars[i]) {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        // A flag: the black flag, a region code of 3 to 6 tags, the cancel tag.
        let flag = start > 0 && chars[start - 1] == '\u{1F3F4}' && (4..=7).contains(&(i - start)) && chars[i - 1] == '\u{E007F}';
        if !flag {
            v[start..i].fill(Some(Odd::Invisible));
        }
    }
    v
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
    let kinds = odds(&chars);
    let mut out = String::with_capacity(s.len());
    let mut n = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let (kind, next) = (kinds[i], chars.get(i + 1).copied());
        i += 1;
        if o.crlf && c == '\r' {
            if next != Some('\n') {
                out.push('\n');
            }
            n += 1;
            continue;
        }
        let rep: Option<&str> = match kind {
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

/// `s` without any `c`, and how many were removed.
pub fn remove_char(s: &str, c: char) -> (String, usize) {
    let n = s.chars().filter(|&x| x == c).count();
    if n == 0 { (s.to_string(), 0) } else { (s.replace(c, ""), n) }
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
    is_mark(c) || matches!(c as u32, 0x200C..=0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F)
}

/// An emoji or pictographic symbol (approximately Extended_Pictographic): what a zero-width
/// joiner glues to the emoji before it.
fn is_pictographic(c: char) -> bool {
    matches!(c as u32,
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x2199 | 0x21A9..=0x21AA | 0x231A..=0x231B | 0x2328 | 0x23CF
        | 0x23E9..=0x23FA | 0x24C2 | 0x25AA..=0x25FE | 0x2600..=0x27BF | 0x2934..=0x2935 | 0x2B05..=0x2B55 | 0x3030 | 0x303D
        | 0x3297 | 0x3299 | 0x1F000..=0x1F1E5 | 0x1F200..=0x1FAFF | 0x1FC00..=0x1FFFD)
}

/// The Hangul syllable type of a jamo or syllable: decomposed Korean (as macOS file names store
/// it) is one visible character per syllable, not one per jamo.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Jamo {
    L,
    V,
    T,
    Lv,
    Lvt,
}

fn jamo(c: char) -> Option<Jamo> {
    let u = c as u32;
    Some(match u {
        0x1100..=0x115F | 0xA960..=0xA97C => Jamo::L,
        0x1160..=0x11A7 | 0xD7B0..=0xD7C6 => Jamo::V,
        0x11A8..=0x11FF | 0xD7CB..=0xD7FB => Jamo::T,
        0xAC00..=0xD7A3 if (u - 0xAC00) % 28 == 0 => Jamo::Lv,
        0xAC00..=0xD7A3 => Jamo::Lvt,
        _ => return None,
    })
}

/// Whether `c` belongs to the same visible character as `p` before it; `ri_run` is how many
/// regional indicators (flag halves) end the text up to `p`.
fn joins(p: char, c: char, ri_run: usize) -> bool {
    if p == '\r' {
        return c == '\n';
    }
    if p.is_control() || c.is_control() {
        return false;
    }
    if extends(c) {
        return true;
    }
    if p == '\u{200D}' {
        return is_pictographic(c);
    }
    if let (Some(a), Some(b)) = (jamo(p), jamo(c)) {
        return match a {
            Jamo::L => b != Jamo::T,
            Jamo::V | Jamo::Lv => matches!(b, Jamo::V | Jamo::T),
            Jamo::T | Jamo::Lvt => b == Jamo::T,
        };
    }
    is_regional(c) && is_regional(p) && ri_run % 2 == 1
}

/// Where the visible character starting at byte `start` ends.
fn cluster_end(s: &str, start: usize) -> usize {
    let mut it = s[start..].char_indices();
    let Some((_, mut prev)) = it.next() else { return start };
    let mut ri = usize::from(is_regional(prev));
    for (i, c) in it {
        if !joins(prev, c, ri) {
            return start + i;
        }
        ri = if is_regional(c) { ri + 1 } else { 0 };
        prev = c;
    }
    s.len()
}

/// The byte range of each visible character, lazily: a caller that stops early (cutting to a
/// limit) does not walk the whole text.
pub fn graphemes(s: &str) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let mut pos = 0;
    std::iter::from_fn(move || {
        if pos >= s.len() {
            return None;
        }
        let end = cluster_end(s, pos);
        let r = pos..end;
        pos = end;
        Some(r)
    })
}

/// How many characters the eye sees: combining marks, variation selectors, skin tones and
/// ZWJ emoji sequences join their base, flag pairs count once, CRLF counts once, Hangul jamo
/// form syllables. An approximation of grapheme clusters (UAX #29) without the full tables.
pub fn grapheme_count(s: &str) -> usize {
    graphemes(s).count()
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

/// Words between spaces (a zero-width space too, but not the soft hyphens, joiners and marks that
/// sit inside a word).
pub fn word_count(s: &str) -> usize {
    s.split(|c: char| c.is_whitespace() || c == '\u{200B}').filter(|w| w.chars().any(|c| c.is_alphanumeric())).count()
}

pub fn stats(s: &str) -> Stats {
    let chars: Vec<char> = s.chars().collect();
    let mut st = Stats { chars: chars.len(), utf8: s.len(), graphemes: grapheme_count(s), words: word_count(s), lines: line_count(s), ..Default::default() };
    let decomp = &tables().decomp;
    for &c in &chars {
        st.utf16 += c.len_utf16();
        if !c.is_ascii() {
            st.non_ascii += 1;
        }
        if decomp.contains_key(&(c as u32)) {
            st.composed += 1;
        } else if ccc(c) > 0 {
            st.marks += 1;
        }
    }
    for k in odds(&chars).into_iter().flatten() {
        if let Some(j) = ODD_KINDS.iter().position(|&x| x == k) {
            st.odd[j] += 1;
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
        // The two letters of a flag emoji, then the symbols and emoji the name search knows.
        if let 0x1F1E6..=0x1F1FF = c as u32 {
            return char::from_u32('A' as u32 + c as u32 - 0x1F1E6).map(|l| format!("REGIONAL INDICATOR SYMBOL LETTER {l}"));
        }
        return NAMED.iter().find(|n| n.0 == c as u32).map(|n| n.1.to_string());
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
/// A list of byte pairs that is valid UTF-8 ("C3 A9") and a list of UTF-16 units with a
/// surrogate pair ("D83D DE00") read as the characters they encode.
pub fn parse_lookup(input: &str) -> Result<Vec<char>, String> {
    // Only plain spaces are trimmed or skipped: a pasted no-break or ideographic space is the very
    // character to look up, and used to vanish.
    let ascii_space = |c: char| c.is_ascii_whitespace();
    let s = input.trim_matches(ascii_space);
    // Nothing but separators: those characters themselves.
    if s.chars().all(|c| c == ',') {
        return Ok(if s.is_empty() { input } else { s }.chars().collect());
    }
    // Only hex numbers separated by spaces or commas: code points ("1EA1 20AC"). A single hex
    // digit is a character, not a code: "a" used to look up U+000A (a line feed) and "7" BEL.
    let toks: Vec<&str> = s.split(|c: char| ascii_space(c) || c == ',').filter(|t| !t.is_empty()).collect();
    if toks.iter().all(|t| (2..=6).contains(&t.len()) && t.chars().all(|c| c.is_ascii_hexdigit())) {
        let vals: Vec<u32> = toks.iter().map(|t| u32::from_str_radix(t, 16).unwrap_or(u32::MAX)).collect();
        // Byte pairs that read as UTF-8 are UTF-8 ("C3 A9" is é, as the table's UTF-8 column
        // copies it); pure ASCII bytes give the same either way.
        if toks.iter().all(|t| t.len() == 2) {
            let bytes: Vec<u8> = vals.iter().map(|&v| v as u8).collect();
            if let Ok(t) = std::str::from_utf8(&bytes) {
                return Ok(t.chars().collect());
            }
        }
        // Four-digit units with a surrogate in them are UTF-16 ("D83D DE00" is 😀).
        if toks.iter().all(|t| t.len() == 4) && vals.iter().any(|v| (0xD800..=0xDFFF).contains(v)) {
            return char::decode_utf16(vals.iter().map(|&v| v as u16)).map(|r| r.map_err(|e| code_char(u32::from(e.unpaired_surrogate())).unwrap_err())).collect();
        }
        return vals.into_iter().map(code_char).collect();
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
        } else if ascii_space(c) || c == ',' {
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
    /// The running job: (generation, slot its result lands in: `Some(None)` when it panicked).
    running: Option<(u64, Arc<Mutex<Option<Option<R>>>>)>,
    /// The generation of the last job that panicked instead of giving a result.
    failed: Option<u64>,
}

impl<R: Send + 'static> Newest<R> {
    pub fn new() -> Self {
        Newest { running: None, failed: None }
    }

    /// A job is in flight (possibly for an outdated input).
    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    /// Takes a finished job's result. It is returned only when it was made for `current`;
    /// a stale result is dropped. Either way a finished job frees the way for the next one. A job
    /// that panicked frees it too (it used to stay "running" forever, the page stuck loading);
    /// `take_failed` then tells for which generation.
    pub fn poll(&mut self, current: u64) -> Option<R> {
        let (g, slot) = self.running.as_ref()?;
        let done = slot.lock().unwrap_or_else(|e| e.into_inner()).take()?;
        let g = *g;
        self.running = None;
        match done {
            Some(r) => (g == current).then_some(r),
            None => {
                self.failed = Some(g);
                None
            }
        }
    }

    /// The generation of a job that panicked since the last call, if any.
    pub fn take_failed(&mut self) -> Option<u64> {
        self.failed.take()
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
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).ok();
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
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
// ----- lengths: graphemes, code points, UTF-16, UTF-8 -----

/// How many code points of one visible character the length tab lists.
const GRAPHEME_CPS_SHOWN: usize = 12;

/// "U+0065 U+0301" for the first code points of a visible character of `total` code points;
/// "+N" says how many more there are.
fn cluster_codes(shown: &[char], total: usize) -> String {
    let mut s = shown.iter().map(|&c| ucode(c)).collect::<Vec<_>>().join(" ");
    if total > shown.len() {
        s.push_str(&format!(" +{}", total - shown.len()));
    }
    s
}

/// The byte range of each visible character (grapheme cluster), split as `grapheme_count`
/// counts them.
pub fn grapheme_spans(s: &str) -> Vec<std::ops::Range<usize>> {
    graphemes(s).collect()
}

/// The four ways to measure the length of a string.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum LenUnit {
    /// What the eye sees (grapheme clusters).
    #[default]
    Graphemes,
    /// Unicode code points (Python len, Rust chars().count()).
    Chars,
    /// UTF-16 code units (JavaScript, Java, C# length).
    Utf16,
    /// UTF-8 bytes (file size, Rust / Go len).
    Utf8,
}

pub fn len_in(s: &str, u: LenUnit) -> usize {
    match u {
        LenUnit::Graphemes => grapheme_count(s),
        LenUnit::Chars => s.chars().count(),
        LenUnit::Utf16 => s.chars().map(char::len_utf16).sum(),
        LenUnit::Utf8 => s.len(),
    }
}

/// The start of `s`, at most `max` code points cut between visible characters, and whether
/// anything was left out: what a label shows of a text too long to lay out every frame.
pub fn head_chars(s: &str, max: usize) -> (&str, bool) {
    if s.len() <= max {
        return (s, false);
    }
    let (mut n, mut end) = (0usize, 0usize);
    for g in graphemes(s) {
        n += s[g.clone()].chars().count();
        if n > max {
            return (&s[..end], true);
        }
        end = g.end;
    }
    (s, false)
}

/// `s` cut to at most `limit` units without breaking a visible character.
#[derive(Debug, PartialEq)]
pub struct Cut<'a> {
    /// The longest prefix of whole visible characters that fits.
    pub safe: &'a str,
    /// The text was longer than the limit.
    pub cut: bool,
    /// A blind cut at exactly `limit` units would land inside a visible character (splitting an
    /// accent from its letter, an emoji sequence, a surrogate pair or a UTF-8 sequence).
    pub naive_breaks: bool,
}

pub fn cut_to(s: &str, limit: usize, u: LenUnit) -> Cut<'_> {
    let mut used = 0usize;
    let mut end = 0usize;
    for g in graphemes(s) {
        let n = len_in(&s[g.clone()], u);
        if used + n > limit {
            // A blind cut at `limit` lands on a boundary only if the whole clusters fill it.
            return Cut { safe: &s[..end], cut: true, naive_breaks: used != limit };
        }
        used += n;
        end = g.end;
    }
    Cut { safe: s, cut: false, naive_breaks: false }
}

// ----- confusables (homoglyphs) -----

/// The ASCII letter or digit a character is easily mistaken for: Cyrillic and Greek look-alikes,
/// fullwidth forms, mathematical letters and digits, Roman numerals and a few more.
pub fn confusable_latin(c: char) -> Option<char> {
    if let Some(l) = lookalike(c) {
        return Some(l);
    }
    let u = c as u32;
    match u {
        0xFF01..=0xFF5E => return char::from_u32(u - 0xFF01 + 0x21),
        // Thirteen 52-letter alphabets (bold, italic, script, fraktur, double-struck, sans, mono…).
        0x1D400..=0x1D6A3 => {
            let k = ((u - 0x1D400) % 52) as u8;
            return Some(if k < 26 { (b'A' + k) as char } else { (b'a' + k - 26) as char });
        }
        0x1D7CE..=0x1D7FF => return Some((b'0' + ((u - 0x1D7CE) % 10) as u8) as char),
        _ => {}
    }
    Some(match c {
        'ı' | 'ɩ' | 'ι' | 'ⅰ' => 'i',
        'ɑ' | 'α' => 'a',
        'ɡ' => 'g',
        'ℓ' | 'ⅼ' | 'ӏ' => 'l',
        '\u{212A}' => 'K',
        'κ' => 'k',
        'Ⅰ' | 'Ӏ' => 'I',
        'Ⅴ' => 'V',
        'ⅴ' | 'ν' | 'ѵ' => 'v',
        'Ⅹ' => 'X',
        'ⅹ' => 'x',
        'Ⅽ' | 'Ϲ' => 'C',
        'ⅽ' | 'ϲ' => 'c',
        'Ⅾ' => 'D',
        'ⅾ' => 'd',
        'Ⅿ' => 'M',
        'ⅿ' => 'm',
        'ԛ' => 'q',
        'ԝ' => 'w',
        'ρ' => 'p',
        'ϳ' => 'j',
        _ => return None,
    })
}

/// A hidden char that changes nothing visible (dropped by the skeleton).
fn is_hidden(c: char) -> bool {
    is_invisible(c) || is_bidi(c) || is_tag_char(c) || c == '\u{200D}' || matches!(c as u32, 0xFE00..=0xFE0F)
}

/// What a text looks like, for comparing look-alikes (a simplified UTS #39 skeleton): hidden
/// chars dropped, look-alikes mapped to Latin, I / 1 / | read as l and 0 as o, "rn" as m and
/// "vv" as w, case ignored. Two texts with the same skeleton are easy to mistake for each other.
pub fn skeleton(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in nfd_chars(s) {
        if is_hidden(c) {
            continue;
        }
        let c = confusable_latin(c).unwrap_or(c);
        let c = match c {
            'I' | '1' | '|' | 'ǀ' => 'l',
            '0' => 'o',
            _ => c,
        };
        out.extend(c.to_lowercase());
    }
    out.replace("rn", "m").replace("vv", "w")
}

/// The writing system of a letter (None for digits, punctuation, symbols).
pub fn script_of(c: char) -> Option<&'static str> {
    if !c.is_alphabetic() {
        return None;
    }
    Some(match c as u32 {
        // Modifier letters ("Hawaiʻi") and letterlike symbols belong to no script.
        0x02B0..=0x02FF | 0x2100..=0x214F => return None,
        // With phonetic letters, superscripts ("xⁿ") and the ligatures of PDF text ("ﬁle").
        0x0000..=0x02AF | 0x1D00..=0x1DBF | 0x1E00..=0x1EFF | 0x2071..=0x209C | 0x2C60..=0x2C7F | 0xA720..=0xA7FF | 0xAB30..=0xAB6F | 0xFB00..=0xFB06 | 0xFF21..=0xFF5A
        | 0x1D400..=0x1D6A3 => "Latin",
        0x0370..=0x03FF | 0x1F00..=0x1FFF => "Greek",
        0x0400..=0x052F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => "Cyrillic",
        0x0530..=0x058F => "Armenian",
        0x0590..=0x05FF | 0xFB1D..=0xFB4F => "Hebrew",
        0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => "Arabic",
        0x0E00..=0x0E7F => "Thai",
        0x13A0..=0x13FF => "Cherokee",
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => "Kana",
        0x3005..=0x3007 | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFD => "Han",
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => "Hangul",
        0x2160..=0x2188 => "Number forms",
        _ => "Other",
    })
}

/// The scripts used by the letters of `s`, in order of first use.
pub fn scripts(s: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for c in s.chars() {
        if let Some(sc) = script_of(c) {
            if !out.contains(&sc) {
                out.push(sc);
            }
        }
    }
    out
}

/// A word that may not be what it looks like.
#[derive(Clone, Debug, PartialEq)]
pub struct WordFlag {
    pub word: String,
    /// Index (in chars) of the word in the text.
    pub at: usize,
    pub scripts: Vec<&'static str>,
    /// Each look-alike in the word and the Latin letter it imitates.
    pub fakes: Vec<(char, char)>,
    /// Hidden chars inside the word (zero-width, direction marks…).
    pub hidden: usize,
}

/// The words that mix writing systems, use look-alike letters among Latin text, or hide
/// invisible chars. Words wholly in another script (Russian, Greek) count only when every letter
/// imitates a Latin one and the text also has Latin letters ("аррӏе" next to English).
pub fn confusable_words(s: &str) -> Vec<WordFlag> {
    let chars: Vec<char> = s.chars().collect();
    let latin_ctx = chars.iter().any(|c| c.is_ascii_alphabetic());
    // Not fullwidth punctuation: it made a "fake" of every Latin word before a Chinese comma.
    let fake = |c: char| if c.is_ascii() { None } else { confusable_latin(c).filter(char::is_ascii_alphanumeric) };
    let in_word = |c: char| c.is_alphanumeric() || is_mark(c) || is_hidden(c) || fake(c).is_some();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        // The tail of an emoji before a word ("❤️abc") is not hidden in the word.
        let emoji_tail = i > 0 && extends(chars[i]) && is_hidden(chars[i]) && (is_pictographic(chars[i - 1]) || extends(chars[i - 1]));
        if emoji_tail || !in_word(chars[i]) || is_hidden(chars[i]) && !chars.get(i + 1).is_some_and(|&n| n.is_alphanumeric()) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && in_word(chars[i]) {
            i += 1;
        }
        let word: String = chars[start..i].iter().collect();
        let sc: Vec<&'static str> = scripts(&word).into_iter().filter(|s| *s != "Number forms").collect();
        let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
        let fakes: Vec<(char, char)> = word.chars().filter_map(|c| fake(c).map(|l| (c, l))).collect();
        // A keycap emoji ("1️⃣") holds a variation selector for its look, not to hide anything.
        let hidden = (start..i).filter(|&k| is_hidden(chars[k]) && !(chars[k] == '\u{FE0F}' && chars[start..k].last().is_some_and(|c| c.is_ascii_digit()))).count();
        // Han, Kana and Hangul mix with each other and with Latin in normal writing (UTS #39
        // "highly restrictive"); any two of the other scripts in one word do not.
        let mixed = sc.iter().filter(|s| !matches!(**s, "Han" | "Kana" | "Hangul")).count() > 1;
        let fake_latin = !fakes.is_empty() && (sc.contains(&"Latin") || (latin_ctx && letters.len() >= 2 && letters.iter().all(|&c| fake(c).is_some())));
        if mixed || fake_latin || hidden > 0 {
            out.push(WordFlag { word, at: start, scripts: sc, fakes, hidden });
        }
    }
    out
}

/// How two texts compare.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Same {
    Identical,
    /// Different code points that look the same.
    Confusable,
    Different,
}

pub fn compare(a: &str, b: &str) -> Same {
    if a == b {
        Same::Identical
    } else if skeleton(a) == skeleton(b) {
        Same::Confusable
    } else {
        Same::Different
    }
}

/// Where two texts differ, char by char: (index in `a`, char of `a`, char of `b`), at most `max`.
/// The texts are aligned first: compared place by place, one hidden char made everything after it
/// differ, and the char to blame was lost among them.
pub fn char_diffs(a: &str, b: &str, max: usize) -> Vec<(usize, Option<char>, Option<char>)> {
    let (va, vb): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let pre = va.iter().zip(&vb).take_while(|(x, y)| x == y).count();
    let suf = va[pre..].iter().rev().zip(vb[pre..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (x, y) = (&va[pre..va.len() - suf], &vb[pre..vb.len() - suf]);
    let (n, m) = (x.len(), y.len());
    // The table below would be too big: place by place after all.
    if n.saturating_mul(m) > 1_000_000 {
        return (0..n.max(m)).map(|i| (pre + i, x.get(i).copied(), y.get(i).copied())).filter(|d| d.1 != d.2).take(max).collect();
    }
    // cost[i][j]: the fewest changes that turn x[i..] into y[j..].
    let w = m + 1;
    let mut cost = vec![0u32; (n + 1) * w];
    for i in (0..=n).rev() {
        for j in (0..=m).rev() {
            cost[i * w + j] = if i == n {
                (m - j) as u32
            } else if j == m {
                (n - i) as u32
            } else {
                let swap = cost[(i + 1) * w + j + 1] + u32::from(x[i] != y[j]);
                swap.min(1 + cost[(i + 1) * w + j]).min(1 + cost[i * w + j + 1])
            };
        }
    }
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while (i < n || j < m) && out.len() < max {
        let at = cost[i * w + j];
        if i < n && j < m && at == cost[(i + 1) * w + j + 1] + u32::from(x[i] != y[j]) {
            if x[i] != y[j] {
                out.push((pre + i, Some(x[i]), Some(y[j])));
            }
            i += 1;
            j += 1;
        } else if i < n && at == 1 + cost[(i + 1) * w + j] {
            out.push((pre + i, Some(x[i]), None));
            i += 1;
        } else {
            out.push((pre + i, None, Some(y[j])));
            j += 1;
        }
    }
    out
}

// ----- search by name -----

/// Emoji and symbols the name search knows besides the Latin letters, ASCII and the special
/// chars above: code point, name (CLDR short name for emoji), extra keywords (some Vietnamese).
const NAMED: &[(u32, &str, &str)] = &[
    (0x1F600, "GRINNING FACE", "smile happy cười"),
    (0x1F601, "BEAMING FACE WITH SMILING EYES", "smile grin cười"),
    (0x1F602, "FACE WITH TEARS OF JOY", "laugh lol cười"),
    (0x1F603, "GRINNING FACE WITH BIG EYES", "smile happy cười"),
    (0x1F604, "GRINNING FACE WITH SMILING EYES", "smile happy cười"),
    (0x1F605, "GRINNING FACE WITH SWEAT", "phew cười"),
    (0x1F606, "GRINNING SQUINTING FACE", "laugh cười"),
    (0x1F609, "WINKING FACE", "wink nháy mắt"),
    (0x1F60A, "SMILING FACE WITH SMILING EYES", "blush smile cười"),
    (0x1F60D, "SMILING FACE WITH HEART-EYES", "love yêu"),
    (0x1F60E, "SMILING FACE WITH SUNGLASSES", "cool ngầu"),
    (0x1F610, "NEUTRAL FACE", "meh"),
    (0x1F611, "EXPRESSIONLESS FACE", "blank"),
    (0x1F618, "FACE BLOWING A KISS", "kiss hôn"),
    (0x1F61C, "WINKING FACE WITH TONGUE", "tongue joke"),
    (0x1F620, "ANGRY FACE", "mad giận"),
    (0x1F621, "ENRAGED FACE", "pouting mad giận"),
    (0x1F622, "CRYING FACE", "sad tear khóc"),
    (0x1F62D, "LOUDLY CRYING FACE", "sob sad khóc"),
    (0x1F62E, "FACE WITH OPEN MOUTH", "wow surprised ngạc nhiên"),
    (0x1F631, "FACE SCREAMING IN FEAR", "scream sợ"),
    (0x1F633, "FLUSHED FACE", "embarrassed ngại"),
    (0x1F634, "SLEEPING FACE", "sleep zzz ngủ"),
    (0x1F637, "FACE WITH MEDICAL MASK", "sick mask ốm"),
    (0x1F641, "SLIGHTLY FROWNING FACE", "sad buồn"),
    (0x1F642, "SLIGHTLY SMILING FACE", "smile cười"),
    (0x1F643, "UPSIDE-DOWN FACE", "silly"),
    (0x1F644, "FACE WITH ROLLING EYES", "eyeroll"),
    (0x1F910, "ZIPPER-MOUTH FACE", "secret quiet"),
    (0x1F912, "FACE WITH THERMOMETER", "sick fever ốm sốt"),
    (0x1F914, "THINKING FACE", "think hmm suy nghĩ"),
    (0x1F923, "ROLLING ON THE FLOOR LAUGHING", "rofl laugh cười"),
    (0x1F92E, "FACE VOMITING", "sick nôn"),
    (0x1F92F, "EXPLODING HEAD", "mind blown"),
    (0x1F970, "SMILING FACE WITH HEARTS", "love yêu"),
    (0x1F971, "YAWNING FACE", "tired bored ngáp"),
    (0x1F973, "PARTYING FACE", "party celebrate tiệc"),
    (0x1F97A, "PLEADING FACE", "please puppy eyes"),
    (0x1F480, "SKULL", "dead đầu lâu"),
    (0x1F47B, "GHOST", "boo ma"),
    (0x1F47D, "ALIEN", "ufo người ngoài hành tinh"),
    (0x1F916, "ROBOT", "bot rô bốt"),
    (0x1F4A9, "PILE OF POO", "poop"),
    (0x1F648, "SEE-NO-EVIL MONKEY", "monkey khỉ"),
    (0x1F44D, "THUMBS UP", "like ok yes thích"),
    (0x1F44E, "THUMBS DOWN", "dislike no"),
    (0x1F44C, "OK HAND", "ok perfect"),
    (0x270C, "VICTORY HAND", "peace"),
    (0x1F91D, "HANDSHAKE", "deal agreement bắt tay"),
    (0x1F44F, "CLAPPING HANDS", "clap applause vỗ tay"),
    (0x1F64F, "FOLDED HANDS", "please thanks pray cảm ơn"),
    (0x1F4AA, "FLEXED BICEPS", "strong mạnh"),
    (0x1F44B, "WAVING HAND", "hello bye wave chào"),
    (0x270B, "RAISED HAND", "stop high five"),
    (0x261D, "INDEX POINTING UP", "point"),
    (0x1F446, "BACKHAND INDEX POINTING UP", "point"),
    (0x1F447, "BACKHAND INDEX POINTING DOWN", "point"),
    (0x1F448, "BACKHAND INDEX POINTING LEFT", "point"),
    (0x1F449, "BACKHAND INDEX POINTING RIGHT", "point"),
    (0x1F440, "EYES", "look see mắt"),
    (0x1F9E0, "BRAIN", "smart não"),
    (0x2764, "RED HEART", "love tim yêu"),
    (0x1F494, "BROKEN HEART", "tim vỡ"),
    (0x1F495, "TWO HEARTS", "love tim"),
    (0x1F499, "BLUE HEART", "tim"),
    (0x1F49A, "GREEN HEART", "tim"),
    (0x1F49B, "YELLOW HEART", "tim"),
    (0x1F49C, "PURPLE HEART", "tim"),
    (0x1F5A4, "BLACK HEART", "tim"),
    (0x1F90D, "WHITE HEART", "tim"),
    (0x1F525, "FIRE", "hot lit lửa"),
    (0x2728, "SPARKLES", "shiny new lấp lánh"),
    (0x2B50, "STAR", "favourite sao"),
    (0x1F31F, "GLOWING STAR", "sao"),
    (0x26A1, "HIGH VOLTAGE", "lightning zap điện sét"),
    (0x1F4A5, "COLLISION", "boom nổ"),
    (0x1F4AF, "HUNDRED POINTS", "100 perfect"),
    (0x2705, "CHECK MARK BUTTON", "done ok yes tick xong"),
    (0x2714, "CHECK MARK", "done tick"),
    (0x274C, "CROSS MARK", "no wrong error sai"),
    (0x26A0, "WARNING", "caution alert cảnh báo"),
    (0x26D4, "NO ENTRY", "forbidden cấm"),
    (0x1F6AB, "PROHIBITED", "forbidden cấm"),
    (0x2753, "RED QUESTION MARK", "question hỏi"),
    (0x2757, "RED EXCLAMATION MARK", "important"),
    (0x1F4A1, "LIGHT BULB", "idea ý tưởng"),
    (0x1F4CC, "PUSHPIN", "pin ghim"),
    (0x1F4CE, "PAPERCLIP", "attach đính kèm"),
    (0x1F512, "LOCKED", "lock secure khoá"),
    (0x1F513, "UNLOCKED", "unlock mở khoá"),
    (0x1F511, "KEY", "password chìa khoá"),
    (0x1F50D, "MAGNIFYING GLASS TILTED LEFT", "search find tìm"),
    (0x1F4E7, "E-MAIL", "email mail thư"),
    (0x1F4C5, "CALENDAR", "date lịch"),
    (0x1F4C8, "CHART INCREASING", "graph up tăng"),
    (0x1F4C9, "CHART DECREASING", "graph down giảm"),
    (0x1F4CA, "BAR CHART", "graph stats biểu đồ"),
    (0x1F4DD, "MEMO", "note write ghi chú"),
    (0x1F4C1, "FILE FOLDER", "folder thư mục"),
    (0x1F4BB, "LAPTOP", "computer máy tính"),
    (0x1F5A5, "DESKTOP COMPUTER", "pc máy tính"),
    (0x1F4F1, "MOBILE PHONE", "phone điện thoại"),
    (0x2328, "KEYBOARD", "bàn phím"),
    (0x1F4BE, "FLOPPY DISK", "save lưu"),
    (0x1F41B, "BUG", "insect lỗi con bọ"),
    (0x1F680, "ROCKET", "launch ship deploy tên lửa"),
    (0x1F389, "PARTY POPPER", "tada celebrate chúc mừng"),
    (0x1F381, "WRAPPED GIFT", "present quà"),
    (0x1F382, "BIRTHDAY CAKE", "sinh nhật bánh"),
    (0x1F3C6, "TROPHY", "win cúp"),
    (0x1F947, "1ST PLACE MEDAL", "gold first huy chương"),
    (0x1F3AF, "BULLSEYE", "target goal mục tiêu"),
    (0x1F6A7, "CONSTRUCTION", "wip đang làm"),
    (0x1F527, "WRENCH", "tool fix sửa"),
    (0x1F528, "HAMMER", "tool búa"),
    (0x2699, "GEAR", "settings cài đặt"),
    (0x1F6E0, "HAMMER AND WRENCH", "tools build"),
    (0x1F9EA, "TEST TUBE", "test experiment thử"),
    (0x23F0, "ALARM CLOCK", "time báo thức"),
    (0x23F3, "HOURGLASS NOT DONE", "wait loading chờ"),
    (0x231B, "HOURGLASS DONE", "time"),
    (0x2615, "HOT BEVERAGE", "coffee tea cà phê"),
    (0x1F37A, "BEER MUG", "bia"),
    (0x1F355, "PIZZA", ""),
    (0x1F35C, "STEAMING BOWL", "noodles ramen pho phở"),
    (0x1F35A, "COOKED RICE", "cơm"),
    (0x1F34E, "RED APPLE", "fruit táo"),
    (0x1F34C, "BANANA", "fruit chuối"),
    (0x2600, "SUN", "sunny weather nắng mặt trời"),
    (0x1F319, "CRESCENT MOON", "night trăng"),
    (0x2601, "CLOUD", "weather mây"),
    (0x1F327, "CLOUD WITH RAIN", "rain mưa"),
    (0x2744, "SNOWFLAKE", "snow cold tuyết"),
    (0x1F308, "RAINBOW", "cầu vồng"),
    (0x1F30F, "GLOBE SHOWING ASIA-AUSTRALIA", "world earth trái đất"),
    (0x1F310, "GLOBE WITH MERIDIANS", "web internet"),
    (0x1F3E0, "HOUSE", "home nhà"),
    (0x1F697, "AUTOMOBILE", "car ô tô xe"),
    (0x2708, "AIRPLANE", "plane flight máy bay"),
    (0x1F436, "DOG FACE", "dog chó"),
    (0x1F431, "CAT FACE", "cat mèo"),
    (0x1F40D, "SNAKE", "python rắn"),
    (0x1F984, "UNICORN", "kỳ lân"),
    (0x1F338, "CHERRY BLOSSOM", "flower hoa"),
    (0x1F4B0, "MONEY BAG", "money tiền"),
    (0x1F4B5, "DOLLAR BANKNOTE", "money tiền"),
    (0x1F4B3, "CREDIT CARD", "card thẻ"),
    (0x1F514, "BELL", "notification chuông"),
    (0x1F515, "BELL WITH SLASH", "mute"),
    (0x1F50A, "SPEAKER HIGH VOLUME", "sound loud loa"),
    (0x1F507, "MUTED SPEAKER", "mute tắt tiếng"),
    (0x2B06, "UP ARROW", "mũi tên lên"),
    (0x2B07, "DOWN ARROW", "mũi tên xuống"),
    (0x2B05, "LEFT ARROW", "mũi tên trái"),
    (0x27A1, "RIGHT ARROW", "mũi tên phải"),
    (0x1F504, "COUNTERCLOCKWISE ARROWS BUTTON", "refresh reload"),
    (0x1F534, "RED CIRCLE", "đỏ"),
    (0x1F7E2, "GREEN CIRCLE", "xanh"),
    (0x1F7E1, "YELLOW CIRCLE", "vàng"),
    (0x1F535, "BLUE CIRCLE", "xanh"),
    (0x2191, "UPWARDS ARROW", "mũi tên"),
    (0x2193, "DOWNWARDS ARROW", "mũi tên"),
    (0x2194, "LEFT RIGHT ARROW", "mũi tên"),
    (0x21D0, "LEFTWARDS DOUBLE ARROW", "mũi tên"),
    (0x21D2, "RIGHTWARDS DOUBLE ARROW", "implies mũi tên"),
    (0x21D4, "LEFT RIGHT DOUBLE ARROW", "iff mũi tên"),
    (0x21B5, "DOWNWARDS ARROW WITH CORNER LEFTWARDS", "return enter key phím"),
    (0x21E7, "UPWARDS WHITE ARROW", "shift key phím"),
    (0x2318, "PLACE OF INTEREST SIGN", "command cmd mac key phím"),
    (0x2325, "OPTION KEY", "alt mac phím"),
    (0x2303, "UP ARROWHEAD", "control ctrl mac phím"),
    (0x232B, "ERASE TO THE LEFT", "backspace delete phím"),
    (0x238B, "BROKEN CIRCLE WITH NORTHWEST ARROW", "escape esc phím"),
    (0x2200, "FOR ALL", "math toán"),
    (0x2202, "PARTIAL DIFFERENTIAL", "math đạo hàm"),
    (0x2203, "THERE EXISTS", "math toán"),
    (0x2205, "EMPTY SET", "math rỗng"),
    (0x2206, "INCREMENT", "delta math"),
    (0x2208, "ELEMENT OF", "math thuộc"),
    (0x2209, "NOT AN ELEMENT OF", "math"),
    (0x220F, "N-ARY PRODUCT", "math tích"),
    (0x2211, "N-ARY SUMMATION", "sum sigma math tổng"),
    (0x221A, "SQUARE ROOT", "sqrt math căn"),
    (0x221E, "INFINITY", "math vô cực"),
    (0x2227, "LOGICAL AND", "math và"),
    (0x2228, "LOGICAL OR", "math hoặc"),
    (0x2229, "INTERSECTION", "math giao"),
    (0x222A, "UNION", "math hợp"),
    (0x222B, "INTEGRAL", "math tích phân"),
    (0x2248, "ALMOST EQUAL TO", "approx math xấp xỉ"),
    (0x2260, "NOT EQUAL TO", "math khác"),
    (0x2261, "IDENTICAL TO", "math"),
    (0x2264, "LESS-THAN OR EQUAL TO", "math"),
    (0x2265, "GREATER-THAN OR EQUAL TO", "math"),
    (0x2282, "SUBSET OF", "math"),
    (0x2283, "SUPERSET OF", "math"),
    (0x00B5, "MICRO SIGN", "mu"),
    (0x03B1, "GREEK SMALL LETTER ALPHA", "alpha"),
    (0x03B2, "GREEK SMALL LETTER BETA", "beta"),
    (0x03BB, "GREEK SMALL LETTER LAMDA", "lambda"),
    (0x03BC, "GREEK SMALL LETTER MU", "mu"),
    (0x03C0, "GREEK SMALL LETTER PI", "pi"),
    (0x03C3, "GREEK SMALL LETTER SIGMA", "sigma"),
    (0x0394, "GREEK CAPITAL LETTER DELTA", "delta"),
    (0x03A9, "GREEK CAPITAL LETTER OMEGA", "omega ohm"),
    (0x00B9, "SUPERSCRIPT ONE", "mũ"),
    (0x00B2, "SUPERSCRIPT TWO", "squared mũ"),
    (0x00B3, "SUPERSCRIPT THREE", "cubed mũ"),
    (0x00BC, "VULGAR FRACTION ONE QUARTER", "phân số"),
    (0x00BD, "VULGAR FRACTION ONE HALF", "phân số"),
    (0x00BE, "VULGAR FRACTION THREE QUARTERS", "phân số"),
    (0x00A2, "CENT SIGN", "money currency tiền"),
    (0x00A3, "POUND SIGN", "money currency gbp tiền"),
    (0x00A5, "YEN SIGN", "money currency jpy tiền"),
    (0x20A9, "WON SIGN", "money currency krw tiền"),
    (0x20B9, "INDIAN RUPEE SIGN", "money currency inr tiền"),
    (0x20BD, "RUBLE SIGN", "money currency rub tiền"),
    (0x20BF, "BITCOIN SIGN", "money currency btc tiền"),
    (0x00A1, "INVERTED EXCLAMATION MARK", ""),
    (0x00BF, "INVERTED QUESTION MARK", ""),
    (0x00A6, "BROKEN BAR", ""),
    (0x00A7, "SECTION SIGN", "law điều"),
    (0x00B6, "PILCROW SIGN", "paragraph đoạn"),
    (0x00AC, "NOT SIGN", "math"),
    (0x2116, "NUMERO SIGN", "number số"),
    (0x2103, "DEGREE CELSIUS", "temperature nhiệt độ"),
    (0x2109, "DEGREE FAHRENHEIT", "temperature nhiệt độ"),
    (0x2713, "CHECK MARK", "tick done"),
    (0x2717, "BALLOT X", "cross no"),
    (0x2610, "BALLOT BOX", "checkbox ô"),
    (0x2611, "BALLOT BOX WITH CHECK", "checkbox ô"),
    (0x2605, "BLACK STAR", "sao"),
    (0x2606, "WHITE STAR", "sao"),
    (0x2660, "BLACK SPADE SUIT", "cards bích"),
    (0x2663, "BLACK CLUB SUIT", "cards nhép"),
    (0x2665, "BLACK HEART SUIT", "cards cơ tim"),
    (0x2666, "BLACK DIAMOND SUIT", "cards rô"),
    (0x25CF, "BLACK CIRCLE", "dot bullet chấm"),
    (0x25CB, "WHITE CIRCLE", "circle"),
    (0x25A0, "BLACK SQUARE", "square vuông"),
    (0x25A1, "WHITE SQUARE", "square vuông"),
    (0x25B2, "BLACK UP-POINTING TRIANGLE", "triangle tam giác"),
    (0x25BC, "BLACK DOWN-POINTING TRIANGLE", "triangle tam giác"),
    (0x25B6, "BLACK RIGHT-POINTING TRIANGLE", "play triangle tam giác"),
    (0x25C0, "BLACK LEFT-POINTING TRIANGLE", "triangle tam giác"),
    (0x2500, "BOX DRAWINGS LIGHT HORIZONTAL", "line kẻ"),
    (0x2502, "BOX DRAWINGS LIGHT VERTICAL", "line kẻ"),
    (0x250C, "BOX DRAWINGS LIGHT DOWN AND RIGHT", "corner kẻ"),
    (0x2514, "BOX DRAWINGS LIGHT UP AND RIGHT", "corner tree kẻ"),
    (0x251C, "BOX DRAWINGS LIGHT VERTICAL AND RIGHT", "tree kẻ"),
    (0x2588, "FULL BLOCK", "block"),
    (0x2591, "LIGHT SHADE", "shade"),
    (0x2023, "TRIANGULAR BULLET", "bullet"),
];

/// Every character the name search knows: (char, NAME, keywords).
fn name_index() -> &'static [(char, String, &'static str)] {
    static IDX: OnceLock<Vec<(char, String, &'static str)>> = OnceLock::new();
    IDX.get_or_init(|| {
        let mut v: Vec<(char, String, &'static str)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let ranges = [0x20u32..=0x7E, 0xA0..=0x24F, 0x300..=0x36F, 0x1E00..=0x1EFF];
        let known = KNOWN.iter().map(|k| k.0);
        for u in ranges.into_iter().flatten().chain(known) {
            if let Some(c) = char::from_u32(u) {
                if let Some(n) = name(c) {
                    if seen.insert(c) {
                        v.push((c, n, ""));
                    }
                }
            }
        }
        for &(u, n, k) in NAMED {
            if let Some(c) = char::from_u32(u) {
                if seen.insert(c) {
                    v.push((c, n.to_string(), k));
                }
            }
        }
        v
    })
}

/// Characters whose name (or keywords) hold every word of `q`, best first: the exact name, then
/// names starting with it, then whole-word matches, then the rest; at most `max`.
pub fn search_names(q: &str, max: usize) -> Vec<(char, String)> {
    let q = q.trim().to_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u8, char, &String)> = Vec::new();
    for (c, n, k) in name_index() {
        let nl = n.to_lowercase();
        let hay = format!("{nl} {k}");
        if !terms.iter().all(|t| hay.contains(t)) {
            continue;
        }
        let words: Vec<&str> = hay.split(|c: char| c == ' ' || c == '-').collect();
        let rank = if nl == q {
            0
        } else if nl.starts_with(&q) {
            1
        } else if terms.iter().all(|t| words.contains(t)) {
            2
        } else {
            3
        };
        hits.push((rank, *c, n));
    }
    hits.sort_by_key(|h| (h.0, h.1));
    hits.into_iter().take(max).map(|(_, c, n)| (c, n.clone())).collect()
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
    /// Spaces and tabs at the end of lines (what the "trailing" option removes).
    pub trailing: usize,
}

fn trailing_count(s: &str) -> usize {
    s.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).map(|l| l.len() - l.trim_end_matches([' ', '\t']).len()).sum()
}

impl Analysis {
    pub fn odd_at(&self, i: usize) -> Option<Odd> {
        self.odd.get(i).and_then(|&k| if k == 0 { None } else { ODD_KINDS.get(k as usize - 1).copied() })
    }
}

pub fn analyze(s: &str) -> Analysis {
    let chars: Vec<char> = s.chars().collect();
    let odd = odds(&chars).into_iter().map(|k| k.and_then(|k| ODD_KINDS.iter().position(|&x| x == k)).map_or(0, |j| j as u8 + 1)).collect();
    let smart = chars.iter().filter(|&&c| smart_ascii(c).is_some()).count();
    let cr = chars.iter().filter(|&&c| c == '\r').count();
    Analysis { stats: stats(s), form: detect_form(s), odd, smart, cr, trailing: trailing_count(s), chars }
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
        let shown = match glyph(r.c, r.odd) {
            // A bare quote opens a quoted cell: a spreadsheet put all the rows after it in one cell.
            _ if r.c == '"' => "\"\"\"\"".to_string(),
            Glyph::Tag(s) | Glyph::Text(s) => s,
        };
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
    Length,
    Confuse,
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
    /// The "cut to a limit" tool of the length tab.
    cut_limit: usize,
    cut_unit: LenUnit,
    /// The characters last copied or picked on the lookup tab, newest first.
    recent: String,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { tab: Tab::Chars, filter: Filter::All, dedup: false, clean: CleanOpts::default(), vn: VnOut::Nfc, dd: true, cut_limit: 280, cut_unit: LenUnit::Graphemes, recent: String::new() }
    }
}

/// How many characters found by name are shown.
const NAME_MAX: usize = 240;

/// How many recently used characters are kept.
const RECENT_MAX: usize = 24;

/// `c` moved (or added) to the front of the recent characters.
fn push_recent(list: &str, c: char) -> String {
    std::iter::once(c).chain(list.chars().filter(|&x| x != c)).take(RECENT_MAX).collect()
}

/// The height of the input box: its text's, estimated from the counts and the characters that fit
/// in a row, so a short text leaves the room to the results; at most `cap`.
fn input_height(lines: usize, chars: usize, per_row: usize, cap: f32) -> f32 {
    let rows = lines + chars / per_row.max(1);
    (rows.min(1000) as f32 * 16.0 + 24.0).clamp(76.0, cap.max(76.0))
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-unicode.json")
}

fn shot_mode() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// How long the options must stay unchanged before they are written (dragging the cut limit
/// used to write the file on every frame).
const SAVE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(800);

/// When a change first seen at `since` is due to be saved: `None` if now, else how long to wait.
fn save_wait(since: std::time::Instant, now: std::time::Instant) -> Option<std::time::Duration> {
    let age = now.saturating_duration_since(since);
    if age >= SAVE_DEBOUNCE { None } else { Some(SAVE_DEBOUNCE - age) }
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

fn load_opts() -> Opts {
    // A screenshot run (or a test) shows the defaults, not the user's settings; a screenshot run
    // with its own data folder reads that one.
    if cfg!(test) || (shot_mode() && std::env::var_os("DEVSUITE_NATIVE_DATA_DIR").is_none()) {
        return Opts::default();
    }
    load_kept(&saved_path(), &KEEP_SAVED)
}

/// Set while the settings file could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn save_opts(o: &Opts) {
    // A screenshot run or a test never writes the user's settings, nor is a broken file written
    // over.
    if shot_mode() || cfg!(test) || KEEP_SAVED.load(std::sync::atomic::Ordering::Relaxed) {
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

/// A label whose English is singular here; the dictionary has the plural, for the tab and lists.
fn one(vi: &'static str, en: &'static str) -> &'static str {
    if crate::i18n::english() { en } else { vi }
}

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

/// `glyph`, but the bare code ("1F49D") for a char no loaded font can draw: every such char looked
/// the same, as an empty box.
fn glyph_drawn(ui: &egui::Ui, c: char, odd: Option<Odd>) -> Glyph {
    match glyph(c, odd) {
        Glyph::Text(_) if !ui.fonts_mut(|f| f.has_glyph(&egui::FontId::proportional(17.0), c)) => Glyph::Tag(format!("{:04X}", c as u32)),
        g => g,
    }
}

/// The visible characters of the analysed text, for the length tab.
struct Graphs {
    text: String,
    spans: Vec<std::ops::Range<usize>>,
    /// Indices into `spans` of the characters made of several code points.
    multi: Vec<usize>,
    /// Code points that take a UTF-16 surrogate pair.
    astral: usize,
}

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
    /// The lookup's escape rows (label, value) for the text they were made from: a long paste
    /// used to be escaped twelve times over on every frame.
    esc_cache: Option<(String, Arc<Vec<(&'static str, String)>>)>,
    focus_lookup: bool,
    /// The name search of the lookup tab, and its results for that text.
    name_q: String,
    name_res: Option<(String, Arc<Vec<(char, String)>>)>,
    focus_name: bool,
    /// Grapheme ranges of the analysed text (by analysis generation).
    gr_cache: Option<(u64, Arc<Graphs>)>,
    /// The "cut to a limit" result for (analysis generation, limit, unit): (byte end of the safe
    /// part, was cut, a blind cut breaks a character, the safe part's four lengths).
    cut_cache: Option<((u64, usize, LenUnit), (usize, bool, bool, [usize; 4]))>,
    /// The comparison of the look-alike tab for (analysis generation, other text).
    cmp_cache: Option<(u64, String, Same, Vec<(usize, Option<char>, Option<char>)>)>,
    /// The Vietnamese tab's output length for its cache: (chars, bytes).
    vn_len: (usize, usize),
    /// Only list visible characters made of several code points.
    only_multi: bool,
    /// Look-alike report and skeleton of the analysed text.
    conf_cache: Option<(u64, Arc<(Vec<WordFlag>, String, String)>)>,
    /// The text compared with the input on the look-alike tab.
    cmp_b: String,
    /// When the options last changed without being written yet (debounced save).
    dirty_since: Option<std::time::Instant>,
}

impl Default for State {
    fn default() -> Self {
        let o = load_opts();
        // DEVSUITE_NATIVE_UNICODE_DEMO (screenshot runs only): start with the sample text and look
        // the variable's value up; "name:heart|2764" searches by name (and looks 2764 up),
        // "cmp:a|b" inspects the text a and compares it with b.
        let demo = if shot_mode() && !cfg!(test) { std::env::var("DEVSUITE_NATIVE_UNICODE_DEMO").ok() } else { None };
        let (mut lookup, mut name_q, mut cmp_b) = (String::new(), String::new(), String::new());
        let mut input = if demo.is_some() { SAMPLE.to_string() } else { String::new() };
        if let Some(d) = demo.as_deref() {
            let two = |x: &str| x.split_once('|').map_or((x.to_string(), String::new()), |(a, b)| (a.to_string(), b.to_string()));
            if let Some(x) = d.strip_prefix("name:") {
                (name_q, lookup) = two(x);
            } else if let Some(x) = d.strip_prefix("cmp:") {
                (input, cmp_b) = two(x);
            } else {
                lookup = d.to_string();
            }
        }
        State {
            saved_o: o.clone(),
            o,
            input,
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
            lookup,
            lookup_res: Ok(Vec::new()),
            lookup_parsed: None,
            esc_cache: None,
            focus_lookup: false,
            name_q,
            name_res: None,
            focus_name: false,
            gr_cache: None,
            cut_cache: None,
            cmp_cache: None,
            vn_len: (0, 0),
            only_multi: false,
            conf_cache: None,
            cmp_b,
            dirty_since: None,
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // A change still waiting out the save delay is written now, before the app exits.
        if self.dirty_since.take().is_some() || self.o != self.saved_o {
            save_opts(&self.o);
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

    /// Brings back the text kept for undo; the current one takes its place, so what was typed
    /// since is not lost and a second click redoes.
    fn undo(&mut self) {
        let Some(u) = self.undo.take() else { return };
        let cur = std::mem::take(&mut self.input);
        if !cur.is_empty() && cur != u {
            self.undo = Some(cur);
        }
        self.set_input(u);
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
        // The worker died on this text: keep what was shown (or an empty analysis) instead of
        // starting it again on every frame, and say so.
        if self.job.take_failed() == Some(self.gen) {
            self.an.get_or_insert_with(|| Arc::new(analyze("")));
            self.an_gen = self.gen;
            kit::toast(ctx, kit::Kind::Error, t("Không phân tích được văn bản này"));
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
        show_load_problems(&ctx);
        self.refresh(&ctx);

        let bar = kit::toolbar_frame(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_space(3.0);
            // The row starts as tall as its buttons, so the 28 px switch is centred beside them.
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                let before = self.o.tab;
                kit::seg(ui, p, &mut self.o.tab, &[(Tab::Chars, t("Ký tự")), (Tab::Length, t("Độ dài")), (Tab::Confuse, t("Chữ giả")), (Tab::Clean, t("Làm sạch")), (Tab::Viet, t("Tiếng Việt")), (Tab::Lookup, t("Tra mã"))]);
                if self.o.tab == Tab::Lookup && before != Tab::Lookup {
                    self.focus_lookup = true;
                }
                if self.o.tab != Tab::Lookup {
                    // Icons only when the labels do not fit: the last button dropped to a row of
                    // its own, and the page jumped when it came and went.
                    let w = |s: &str| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::proportional(13.0), p.fg).size().x) + 46.0;
                    let need = 13.0 + 8.0 + w(one("Ví dụ", "Example")) + 8.0 + 30.0 + 8.0 + w(t("Hoàn tác"));
                    let compact = ui.available_size_before_wrap().x < need;
                    let label = |s: &'static str| if compact { "" } else { s };
                    // Not at the start of a second row, where it separates nothing.
                    if ui.available_size_before_wrap().x >= 21.0 + 30.0 {
                        kit::tb_sep(ui, p);
                    }
                    if kit::btn(ui, p, "note", label(one("Ví dụ", "Example"))).on_hover_text(t("Điền một đoạn mẫu có ký tự vô hình, NFD và chữ giả Latin")).clicked() {
                        // Nothing to undo when the box was empty (the button would bring back nothing).
                        let old = std::mem::take(&mut self.input);
                        if !old.is_empty() && old != SAMPLE {
                            self.undo = Some(old);
                        }
                        self.set_input(SAMPLE.to_string());
                    }
                    if !self.input.is_empty() && kit::btn(ui, p, "trash", "").on_hover_text(t("Xoá văn bản")).clicked() {
                        self.undo = Some(std::mem::take(&mut self.input));
                        self.changed();
                    }
                    if self.undo.is_some() && kit::btn(ui, p, "history", label(t("Hoàn tác"))).on_hover_text(t("Hoàn tác: trả lại văn bản trước lần thay đổi gần nhất (bấm lần nữa để làm lại)")).clicked() {
                        self.undo();
                    }
                }
            });
            ui.add_space(3.0);
        });
        // On the toolbar's own edge: at the cursor it floated a few pixels under it.
        ui.painter().hline(ui.max_rect().x_range(), bar.response.rect.bottom() - 0.5, Stroke::new(1.0, p.border));

        egui::Frame::new().inner_margin(egui::Margin { left: 10, right: 10, top: 5, bottom: 10 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if self.o.tab == Tab::Lookup {
                egui::ScrollArea::vertical().id_salt("tb-uni-lookup").auto_shrink([false, false]).show(ui, |ui| self.lookup_ui(ui, p));
            } else {
                let h = ui.available_height();
                let cap = (h * if self.o.tab == Tab::Chars { 0.26 } else { 0.3 }).clamp(76.0, 220.0);
                let (lines, chars) = self.an.as_ref().map_or((0, 0), |a| (a.stats.lines, a.stats.graphemes));
                let input_h = input_height(lines, chars, ((ui.available_width() - 16.0) / 7.5).max(1.0) as usize, cap);
                self.input_ui(ui, p, input_h);
                ui.add_space(6.0);
                self.stats_ui(ui, p);
                ui.add_space(8.0);
                let pasted_big = self.busy() && self.an.as_ref().is_some_and(|a| a.chars.is_empty());
                match self.o.tab {
                    // Not "no text yet" while the first big text is being analysed.
                    _ if pasted_big => kit::loading(ui, p, t("Đang phân tích…")),
                    Tab::Chars => self.chars_ui(ui, p),
                    Tab::Clean => {
                        egui::ScrollArea::vertical().id_salt("tb-uni-clean").auto_shrink([false, false]).show(ui, |ui| self.clean_ui(ui, p));
                    }
                    Tab::Length => {
                        egui::ScrollArea::vertical().id_salt("tb-uni-length").auto_shrink([false, false]).show(ui, |ui| self.length_ui(ui, p));
                    }
                    Tab::Confuse => {
                        egui::ScrollArea::vertical().id_salt("tb-uni-confuse").auto_shrink([false, false]).show(ui, |ui| self.confuse_ui(ui, p));
                    }
                    _ => {
                        egui::ScrollArea::vertical().id_salt("tb-uni-viet").auto_shrink([false, false]).show(ui, |ui| self.viet_ui(ui, p));
                    }
                }
            }
        });

        // Debounced: each change restarts the clock; written once the options have been still.
        let now = std::time::Instant::now();
        if self.o != self.saved_o {
            self.saved_o = self.o.clone();
            self.dirty_since = Some(now);
        }
        if let Some(since) = self.dirty_since {
            match save_wait(since, now) {
                None => {
                    self.dirty_since = None;
                    save_opts(&self.o);
                }
                Some(wait) => ctx.request_repaint_after(wait),
            }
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
            chip(ui, p, &tf(format!("{} dòng chữ", s.lines)), t("Tính cả CRLF, CR, LF và U+2028/2029"), None);
            // In a very narrow pane it only pushed the copy button to a row of its own.
            if s.non_ascii > 0 && ui.max_rect().width() >= 420.0 {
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
            if s.chars > 0 && kit::icon_btn(ui, p, "copy", t("Sao chép các số đếm")).clicked() {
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
            // What is left of this row decides how much of the right-aligned group shows: squeezed
            // in whole it was drawn over the checkbox. The button alone gets its own row if needed.
            let count = tf(format!("{} hàng", self.rows.len()));
            let width = |s: &str, size: f32| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), egui::FontId::proportional(size), p.fg).size().x);
            let (btn_w, count_w) = (width(t("Sao chép bảng"), 13.0) + 46.0, width(&count, 12.0));
            let left = ui.available_size_before_wrap().x;
            let own_row = left < btn_w + 8.0;
            let room = if own_row { ui.max_rect().width() } else { left };
            let (show_count, show_keys) = (room >= btn_w + count_w + 16.0, room >= btn_w + count_w + 39.0);
            if own_row {
                ui.end_row();
                ui.set_row_height(30.0);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "table", t("Sao chép bảng")).on_hover_text(t("Sao chép dạng TSV để dán vào bảng tính")).clicked() {
                    ui.ctx().copy_text(rows_tsv(&self.rows, self.o.dedup));
                    kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {} dòng", self.rows.len())));
                }
                if show_count {
                    ui.label(RichText::new(count.as_str()).size(12.0).color(p.fg3));
                }
                if !show_keys {
                    return;
                }
                crate::icons::show(ui, "keyboard", 15.0, p.fg3).on_hover_text(t("Phím tắt (khi không gõ trong ô nhập):\n↑ / ↓: chọn dòng\nHome / End: dòng đầu / dòng cuối\nEnter: tra mã ký tự đang chọn\nBấm đúp một dòng: tra mã\nChuột phải: sao chép mã, tên, UTF-8"));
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
            // Before `show_rows`, which adds the spacing to every row: set inside, the rows were
            // packed tighter than reckoned, and the last ones that fit were missing.
            ui.spacing_mut().item_spacing.y = 0.0;
            let out = area.show_rows(ui, ROW_H, n, |ui, range| {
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
                    RowAction::RemoveAll => {
                        let (out, removed) = remove_char(&self.input, r.c);
                        if removed > 0 {
                            self.undo = Some(std::mem::replace(&mut self.input, out));
                            self.changed();
                            kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã xoá {removed} lần {}; bấm Hoàn tác để lấy lại", ucode(r.c))));
                        }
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
        // The action comes first: under the ten options it was below the fold of a small window.
        // Keyed by the input's generation, not the analysis': while a big text is still being
        // analysed, a result made from the older text would overwrite the newer edits on "apply".
        let key_ok = self.clean_cache.as_ref().is_some_and(|c| c.0 == self.gen && c.1 == self.o.clean);
        if !key_ok {
            let r = clean(&self.input, &self.o.clean);
            self.clean_cache = Some((self.gen, self.o.clean.clone(), Arc::new(r)));
        }
        let res = self.clean_cache.as_ref().map(|c| c.2.clone()).unwrap_or_default();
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
            ui.label(RichText::new(msg).size(12.5).color(if can { p.fg2 } else { kit::ok_text(p) }));
        });
        ui.add_space(10.0);
        card(ui, p, t("Sẽ làm sạch"), |ui| {
            let before = self.o.clean.clone();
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
                (&mut o.trailing, t("Xoá khoảng trắng cuối dòng"), "", a.trailing),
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
            // The row above was drawn with the options as they were.
            if self.o.clean != before {
                ui.ctx().request_repaint();
            }
        });
        ui.add_space(10.0);
        card(ui, p, t("Văn bản, ký tự lạ được đánh dấu"), |ui| {
            if a.stats.odd_total() == 0 {
                ui.label(RichText::new(t("Không thấy ký tự vô hình hay bất thường nào.")).color(kit::ok_text(p)));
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
        let ok = self.vn_cache.as_ref().is_some_and(|c| c.0 == self.gen && c.1 == self.o.vn && c.2 == self.o.dd);
        if !ok {
            let out = match self.o.vn {
                VnOut::Nfc => to_nfc(&self.input),
                VnOut::Nfd => to_nfd(&self.input),
                VnOut::Plain => strip_diacritics(&self.input, self.o.dd),
                VnOut::Slug => slug(&self.input),
            };
            self.vn_len = (out.chars().count(), out.len());
            self.vn_cache = Some((self.gen, self.o.vn, self.o.dd, Arc::new(out)));
        }
        let out = self.vn_cache.as_ref().map(|c| c.3.clone()).unwrap_or_default();
        let same = out.len() == self.input.len() && *out == self.input;
        let info = tf(format!("{} ký tự · {} byte{}", self.vn_len.0, self.vn_len.1, if same { t(" · giống bản gốc") } else { "" }));
        let mut use_it = false;
        egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.label(RichText::new(t("Kết quả")).family(crate::theme::semibold()).size(13.0));
                // Room for the two buttons on the right; a narrow page elides the counts.
                let shown = kit::elide(ui, &info, (ui.available_width() - 150.0).max(0.0), 11.5);
                let r = ui.label(RichText::new(&shown).size(11.5).color(p.fg3));
                if shown != info {
                    r.on_hover_text(info.as_str());
                }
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
        // Rows start as tall as their boxes, so the icons drawn first are level with them.
        let row_h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 30.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            crate::icons::show(ui, "hash", 15.0, p.fg3);
            let w = (ui.available_width() - 38.0).max(120.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.lookup).align(egui::Align2::LEFT_CENTER)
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
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.lookup.clear();
                r.request_focus();
            }
            // Always there (disabled while empty), so both fields end at the same edge as the cards.
            if ui.add_enabled(!self.lookup.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "close", "").on_hover_text(t("Xoá"))).clicked() {
                self.lookup.clear();
            }
        });
        if self.lookup_parsed.as_deref() != Some(self.lookup.as_str()) {
            self.lookup_res = parse_lookup(&self.lookup);
            self.lookup_parsed = Some(self.lookup.clone());
        }
        ui.add_space(6.0);
        self.name_field_ui(ui, p);
        ui.spacing_mut().interact_size.y = row_h;
        ui.add_space(10.0);
        // What is looked up comes above the name results: under up to 240 tiles, a click on one of
        // them seemed to do nothing.
        if matches!(&self.lookup_res, Ok(v) if v.is_empty()) {
            self.name_results_ui(ui, p, f32::INFINITY);
        }
        let chars = match &self.lookup_res {
            Err(e) => {
                notice(ui, p, "alert", &tf(e.clone()), kit::RED);
                ui.add_space(8.0);
                self.name_results_ui(ui, p, f32::INFINITY);
                return;
            }
            // Name results are on screen: no need for the lookup's help.
            Ok(v) if v.is_empty() && !self.name_q.trim().is_empty() => return,
            Ok(v) if v.is_empty() => {
                self.recent_ui(ui, p);
                let mut pick = None;
                kit::empty_state(ui, p, "search", t("Tra ký tự theo mã"), t("Gõ mã theo kiểu nào cũng được: U+, HTML, JavaScript, Rust, Python, CSS, URL, hoặc dán chính ký tự."), |ui| {
                    // Centred by its measured width where the row fits, wrapping in a narrow window.
                    let mut examples = |ui: &mut egui::Ui| {
                        for ex in LOOKUP_EXAMPLES {
                            if kit::btn(ui, p, "", ex).clicked() {
                                pick = Some(ex);
                            }
                        }
                    };
                    if ui.available_width() >= 440.0 {
                        kit::centered_row(ui, &mut examples);
                    } else {
                        ui.horizontal_wrapped(&mut examples);
                    }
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
                    let (head, more) = head_chars(&text, ESC_SHOWN);
                    ui.label(RichText::new(if more { format!("{head}…") } else { head.to_string() }).size(26.0));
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
        // Four rows of tiles: the ways to write the character stay within reach.
        if self.name_results_ui(ui, p, 188.0) {
            ui.add_space(10.0);
        }
        // Keyed by the text `chars` was parsed from: a click above may already have changed
        // `lookup` for the next frame.
        let src = self.lookup_parsed.clone().unwrap_or_default();
        if self.esc_cache.as_ref().is_none_or(|c| c.0 != src) {
            self.esc_cache = Some((src, Arc::new(escape_rows(&chars))));
        }
        let rows = self.esc_cache.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        ui.spacing_mut().interact_size.y = 30.0;
        ui.horizontal(|ui| {
            ui.label(RichText::new(t("Cách viết trong mã nguồn")).family(crate::theme::semibold()).size(13.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "table", t("Sao chép tất cả")).on_hover_text(t("Mọi cách viết, mỗi dòng một cách: tên, Tab, giá trị")).clicked() {
                    let all = rows.iter().map(|(l, v)| format!("{l}\t{v}")).collect::<Vec<_>>().join("\n");
                    ctx.copy_text(all);
                    kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép mọi cách viết"));
                }
            });
        });
        ui.add_space(6.0);
        for (label, value) in rows.iter() {
            result_row(ui, p, label, value);
        }
    }

    /// The "search by name" field of the lookup tab; Enter opens its first result.
    fn name_field_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.focus_name = true;
        }
        let mut enter = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            crate::icons::show(ui, "search", 15.0, p.fg3);
            let w = (ui.available_width() - 38.0).max(120.0);
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.name_q)
                    .align(egui::Align2::LEFT_CENTER)
                    .id_salt("tb-uni-name-edit")
                    .desired_width(w)
                    .min_size(egui::vec2(0.0, 30.0))
                    .hint_text(t("Tìm theo tên: heart, arrow, dong, e circumflex, tim, mũi tên…")),
            );
            let r = r.on_hover_text(t("Tìm ký tự và emoji theo tên tiếng Anh (hoặc vài từ khoá tiếng Việt).\n\nPhím tắt:\nCtrl+F: tới ô tìm theo tên\nEsc: xoá ô\nEnter: tra kết quả đầu tiên\nBấm một ô kết quả: tra mã; chuột phải: sao chép"));
            enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if std::mem::take(&mut self.focus_name) {
                r.request_focus();
            }
            // egui takes the focus away on Esc before the field is drawn: `has_focus` is false by now.
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.name_q.clear();
                r.request_focus();
            }
            if ui.add_enabled(!self.name_q.is_empty(), |ui: &mut egui::Ui| kit::btn(ui, p, "close", "").on_hover_text(t("Xoá"))).clicked() {
                self.name_q.clear();
            }
        });
        let q = self.name_q.trim().to_string();
        if self.name_res.as_ref().is_none_or(|r| r.0 != q) {
            self.name_res = Some((q.clone(), Arc::new(search_names(&q, NAME_MAX + 1))));
        }
        if enter {
            let first = self.name_res.as_ref().and_then(|r| r.1.first()).map(|r| r.0);
            self.picked(&ctx, first, None);
        }
    }

    /// The characters found by name as a grid of tiles, at most `max_h` high; false when nothing
    /// is searched for.
    fn name_results_ui(&mut self, ui: &mut egui::Ui, p: &Palette, max_h: f32) -> bool {
        const MAX: usize = NAME_MAX;
        let ctx = ui.ctx().clone();
        let Some((q, res)) = self.name_res.clone().filter(|r| !r.0.is_empty()) else { return false };
        if res.is_empty() {
            notice(ui, p, "info", &tf(format!("Không có ký tự nào tên chứa \"{q}\". Thử từ tiếng Anh như heart, arrow, check.")), p.fg2);
            return true;
        }
        let more = res.len() > MAX;
        ui.label(RichText::new(if more { tf(format!("Hơn {MAX} kết quả, hiện {MAX} đầu")) } else { tf(format!("{} kết quả", res.len())) }).size(12.0).color(p.fg3));
        let (mut open, mut copied) = (None, None);
        let mut tiles = |ui: &mut egui::Ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                for (c, n) in res.iter().take(MAX) {
                    let resp = char_tile(ui, p, *c, n);
                    if resp.clicked() {
                        open = Some(*c);
                    }
                    if resp.secondary_clicked() {
                        copied = Some(*c);
                    }
                }
            });
        };
        if max_h.is_finite() {
            egui::ScrollArea::vertical().id_salt(("tb-uni-names", q.as_str())).max_height(max_h).auto_shrink([false, true]).show(ui, tiles);
        } else {
            tiles(ui);
        }
        self.picked(&ctx, open, copied);
        true
    }

    /// A tile of the lookup tab was clicked (look it up) or right-clicked (copy it).
    fn picked(&mut self, ctx: &egui::Context, open: Option<char>, copied: Option<char>) {
        if let Some(c) = copied {
            ctx.copy_text(c.to_string());
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép {c}")));
        }
        if let Some(c) = open {
            self.lookup = ucode(c);
        }
        if let Some(c) = open.or(copied) {
            self.o.recent = push_recent(&self.o.recent, c);
        }
    }

    /// The characters last copied or picked, while nothing is being looked up.
    fn recent_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.o.recent.is_empty() {
            return;
        }
        let ctx = ui.ctx().clone();
        let (mut open, mut copied, mut clear) = (None, None, false);
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            ui.label(RichText::new(t("Gần đây")).family(crate::theme::semibold()).size(13.0));
            clear = kit::icon_btn(ui, p, "close", t("Xoá danh sách gần đây")).clicked();
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for c in self.o.recent.chars() {
                let nm = name(c).unwrap_or_else(|| block(c).to_string());
                let resp = char_tile(ui, p, c, &nm);
                if resp.clicked() {
                    open = Some(c);
                }
                if resp.secondary_clicked() {
                    copied = Some(c);
                }
            }
        });
        self.picked(&ctx, open, copied);
        if clear {
            self.o.recent.clear();
        }
    }

    // ----- lengths -----

    fn length_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(a) = self.an.clone() else {
            kit::loading(ui, p, t("Đang phân tích…"));
            return;
        };
        if a.chars.is_empty() {
            let mut sample = false;
            kit::empty_state(ui, p, "hash", t("Chưa có văn bản"), t("Dán văn bản để xem vì sao độ dài khác nhau giữa ký tự hiển thị, điểm mã, UTF-16 và byte UTF-8."), |ui| {
                sample = kit::btn(ui, p, "note", t("Dùng đoạn ví dụ")).clicked();
            });
            if sample {
                self.set_input(SAMPLE.to_string());
            }
            return;
        }
        if self.gr_cache.as_ref().is_none_or(|c| c.0 != self.an_gen) {
            let text: String = a.chars.iter().collect();
            let spans = grapheme_spans(&text);
            let multi: Vec<usize> = spans.iter().enumerate().filter(|(_, r)| text[(*r).clone()].chars().nth(1).is_some()).map(|(i, _)| i).collect();
            let astral = a.chars.iter().filter(|c| c.len_utf16() == 2).count();
            self.gr_cache = Some((self.an_gen, Arc::new(Graphs { text, spans, multi, astral })));
            self.cut_cache = None;
        }
        let Some(gc) = self.gr_cache.as_ref().map(|c| c.1.clone()) else { return };
        let (text, spans) = (&gc.text, &gc.spans);
        let s = &a.stats;
        card(ui, p, t("Bốn cách đếm độ dài"), |ui| {
            let rows: [(&str, usize, &str); 4] = [
                (t("Ký tự hiển thị"), s.graphemes, t("Mắt người thấy; Swift String.count; giới hạn ký tự của mạng xã hội")),
                (t("Điểm mã"), s.chars, t("Python len(), Rust chars().count(), Go utf8.RuneCountInString")),
                (t("Đơn vị UTF-16"), s.utf16, t("JavaScript .length, Java / C# length, nhiều giới hạn API")),
                (t("Byte UTF-8"), s.utf8, t("Kích thước tệp, Rust / Go len(), giới hạn byte của cơ sở dữ liệu")),
            ];
            egui::Grid::new("tb-uni-lens").num_columns(3).spacing(egui::vec2(16.0, 6.0)).show(ui, |ui| {
                for (label, n, help) in rows {
                    ui.label(RichText::new(label).size(12.5).color(p.fg2));
                    ui.label(RichText::new(n.to_string()).size(14.0).family(crate::theme::semibold()).color(p.fg));
                    ui.add(egui::Label::new(RichText::new(help).size(11.5).color(p.fg3)).wrap());
                    ui.end_row();
                }
            });
            let (multi, astral) = (gc.multi.len(), gc.astral);
            if multi > 0 || astral > 0 {
                ui.add_space(4.0);
                ui.label(RichText::new(tf(format!("{multi} ký tự hiển thị ghép từ nhiều điểm mã · {astral} điểm mã cần cặp UTF-16 (emoji, chữ hiếm)"))).size(12.0).color(kit::warn_text(p)));
            }
        });
        ui.add_space(8.0);
        card(ui, p, t("Cắt theo giới hạn"), |ui| {
            // Set before the row: its first label is level with the 30 px boxes after it.
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                ui.label(RichText::new(t("Tối đa")).size(12.0).color(p.fg2));
                ui.add_sized([90.0, 30.0], egui::DragValue::new(&mut self.o.cut_limit).range(0..=1_000_000).speed(1.0));
                kit::seg(ui, p, &mut self.o.cut_unit, &[(LenUnit::Graphemes, t("ký tự hiển thị")), (LenUnit::Chars, t("điểm mã")), (LenUnit::Utf16, "UTF-16"), (LenUnit::Utf8, t("byte UTF-8"))]);
            });
            // Measured once per text, limit and unit, not on every frame (a long text that fits
            // was walked to its end each frame).
            let key = (self.an_gen, self.o.cut_limit, self.o.cut_unit);
            if self.cut_cache.as_ref().is_none_or(|c| c.0 != key) {
                let c = cut_to(text, self.o.cut_limit, self.o.cut_unit);
                let safe = c.safe;
                let lens = [grapheme_count(safe), safe.chars().count(), len_in(safe, LenUnit::Utf16), safe.len()];
                self.cut_cache = Some((key, (safe.len(), c.cut, c.naive_breaks, lens)));
            }
            let Some((_, (end, is_cut, naive, lens))) = self.cut_cache else { return };
            ui.add_space(4.0);
            if !is_cut {
                notice(ui, p, "ok", t("Văn bản đã nằm trong giới hạn, không cần cắt."), kit::GREEN);
                return;
            }
            if naive {
                notice(ui, p, "alert", t("Cắt thẳng ở đúng giới hạn sẽ làm vỡ một ký tự (tách dấu khỏi chữ, tách emoji ghép hoặc cắt giữa chuỗi byte). Bản dưới đây dừng trước ký tự đó."), AMBER);
            } else {
                notice(ui, p, "ok", t("Giới hạn rơi đúng ranh giới ký tự: cắt thẳng cũng an toàn."), kit::GREEN);
            }
            ui.add_space(4.0);
            let safe = &text[..end.min(text.len())];
            ui.horizontal(|ui| {
                let info = tf(format!("{} ký tự hiển thị · {} điểm mã · {} UTF-16 · {} byte", lens[0], lens[1], lens[2], lens[3]));
                let shown = kit::elide(ui, &info, (ui.available_width() - 150.0).max(0.0), 12.0);
                let r = ui.label(RichText::new(&shown).size(12.0).color(p.fg3));
                if shown != info {
                    r.on_hover_text(info.as_str());
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if kit::btn(ui, p, "copy", t("Sao chép bản cắt")).clicked() {
                        ui.ctx().copy_text(safe.to_string());
                        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép bản cắt"));
                    }
                });
            });
            let shown: String = safe.chars().take(PREVIEW_CHARS).collect();
            egui::Frame::new().fill(p.bg2).corner_radius(6).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(shown).monospace()).wrap().selectable(true));
            });
            if lens[1] > PREVIEW_CHARS {
                ui.label(RichText::new(tf(format!("… chỉ hiện {PREVIEW_CHARS} ký tự đầu"))).size(11.5).color(p.fg3));
            }
        });
        ui.add_space(8.0);
        card(ui, p, &tf(format!("Từng ký tự hiển thị ({})", spans.len())), |ui| {
            ui.checkbox(&mut self.only_multi, t("Chỉ ký tự ghép từ nhiều điểm mã"));
            ui.add_space(4.0);
            // Indices into `spans`, from the cache: no per-frame copy of every span.
            let count = if self.only_multi { gc.multi.len() } else { spans.len() };
            let span_at = |k: usize| if self.only_multi { gc.multi[k] } else { k };
            if count == 0 {
                ui.label(RichText::new(t("Không có ký tự ghép nào: mỗi ký tự hiển thị là một điểm mã.")).size(12.0).color(kit::ok_text(p)));
                return;
            }
            let font = egui::FontId::new(11.5, crate::theme::semibold());
            let w = ui.available_width();
            let cols = [0.0, 48.0, 128.0, 212.0, 272.0];
            let (hr, _) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
            for (x, h) in cols.iter().zip(["#", one("Ký tự", "Character"), t("Điểm mã"), "UTF-8", "UTF-16"]) {
                ui.painter().text(egui::pos2(hr.left() + x + 6.0, hr.center().y), egui::Align2::LEFT_CENTER, h, font.clone(), p.fg2);
            }
            ui.painter().text(egui::pos2(hr.left() + 338.0, hr.center().y), egui::Align2::LEFT_CENTER, t("Mã"), font.clone(), p.fg2);
            ui.painter().hline(hr.x_range(), hr.bottom(), Stroke::new(1.0, p.border));
            ui.spacing_mut().item_spacing.y = 0.0;
            egui::ScrollArea::vertical().id_salt("tb-uni-graphemes").max_height(360.0).auto_shrink([false, true]).show_rows(ui, ROW_H, count, |ui, range| {
                for k in range {
                    let i = &span_at(k);
                    let g = &text[spans[*i].clone()];
                    // Only the first code points are shown: one "zalgo" cluster can hold
                    // thousands of marks, and naming each of them every frame froze the page.
                    let n_cp = g.chars().count();
                    let cps: Vec<char> = g.chars().take(GRAPHEME_CPS_SHOWN).collect();
                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_H), Sense::click());
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let (h, _) = kit::anim(ui, &resp);
                    if h > 0.0 {
                        ui.painter().rect_filled(rect, 0.0, p.bg2.gamma_multiply(h));
                    }
                    if n_cp > 1 {
                        ui.painter().rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())), 0.0, AMBER);
                    }
                    let y = rect.center().y;
                    let at = |x: f32| egui::pos2(rect.left() + x + 6.0, y);
                    let painter = ui.painter();
                    painter.text(at(cols[0]), egui::Align2::LEFT_CENTER, (i + 1).to_string(), egui::FontId::proportional(12.0), p.fg3);
                    let kind = odd(None, cps[0], None);
                    let shown = if n_cp == 1 {
                        glyph_drawn(ui, cps[0], kind)
                    } else if g == "\r\n" {
                        Glyph::Tag("CRLF".into())
                    } else {
                        Glyph::Text(cps.iter().collect())
                    };
                    // Kept in its column: a wide cluster no longer paints over the counts.
                    let glyph_col = egui::Rect::from_x_y_ranges(rect.left() + cols[1]..=rect.left() + cols[2], rect.y_range()).intersect(rect);
                    let clipped = painter.with_clip_rect(glyph_col.intersect(painter.clip_rect()));
                    match shown {
                        // A tag ("NBSP") is a name, not the character: drawn as in the table.
                        Glyph::Tag(s) => paint_tag(&clipped, p, at(cols[1]), s, kind.is_some()),
                        Glyph::Text(s) => {
                            clipped.text(at(cols[1]), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(17.0), p.fg);
                        }
                    }
                    let strong = |n: usize| if n > 1 { kit::warn_text(p) } else { p.fg2 };
                    let mono = egui::FontId::monospace(12.5);
                    painter.text(at(cols[2]), egui::Align2::LEFT_CENTER, n_cp.to_string(), mono.clone(), strong(n_cp));
                    painter.text(at(cols[3]), egui::Align2::LEFT_CENTER, g.len().to_string(), mono.clone(), p.fg2);
                    let u16n = len_in(g, LenUnit::Utf16);
                    painter.text(at(cols[4]), egui::Align2::LEFT_CENTER, u16n.to_string(), mono.clone(), p.fg2);
                    let codes = cluster_codes(&cps, n_cp);
                    let shown = kit::elide(ui, &codes, (rect.width() - 342.0).max(20.0), 12.0);
                    ui.painter().text(egui::pos2(rect.left() + 338.0, y), egui::Align2::LEFT_CENTER, shown, mono, p.fg);
                    // The names are looked up only while the row is hovered.
                    let resp = resp.on_hover_ui(|ui| {
                        let mut tip = cps.iter().map(|&c| format!("{}  {}", ucode(c), name(c).unwrap_or_else(|| block(c).to_string()))).collect::<Vec<_>>();
                        if n_cp > cps.len() {
                            tip.push(tf(format!("… và {} điểm mã nữa", n_cp - cps.len())));
                        }
                        ui.label(format!("{}\n\n{}", tip.join("\n"), t("Bấm để sao chép ký tự này")));
                    });
                    if resp.clicked() {
                        ui.ctx().copy_text(g.to_string());
                        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép ký tự"));
                    }
                }
            });
        });
    }

    // ----- look-alikes -----

    fn confuse_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let Some(a) = self.an.clone() else {
            kit::loading(ui, p, t("Đang phân tích…"));
            return;
        };
        if a.chars.is_empty() {
            let mut sample = false;
            kit::empty_state(ui, p, "shield", t("Chưa có văn bản"), t("Dán tên miền, tên người dùng hay đoạn văn để tìm chữ giả Latin, từ trộn nhiều hệ chữ và ký tự ẩn."), |ui| {
                sample = kit::btn(ui, p, "note", t("Dùng đoạn ví dụ")).clicked();
            });
            if sample {
                self.set_input(SAMPLE.to_string());
            }
            return;
        }
        if self.conf_cache.as_ref().is_none_or(|c| c.0 != self.an_gen) {
            let text: String = a.chars.iter().collect();
            let flags = confusable_words(&text);
            let sk = skeleton(&text);
            self.conf_cache = Some((self.an_gen, Arc::new((flags, sk, text))));
        }
        let Some(cc) = self.conf_cache.as_ref().map(|c| c.1.clone()) else { return };
        let (flags, sk, text) = (&cc.0, &cc.1, &cc.2);
        if flags.is_empty() {
            notice(ui, p, "ok", t("Không thấy chữ giả Latin, từ trộn nhiều hệ chữ hay ký tự ẩn trong từ."), kit::GREEN);
        } else {
            notice(ui, p, "alert", &tf(format!("{} từ đáng ngờ: có thể trông giống chữ khác (giả mạo tên miền, tên người dùng, mã nguồn).", flags.len())), AMBER);
        }
        ui.add_space(8.0);
        if !flags.is_empty() {
            card(ui, p, t("Từ đáng ngờ"), |ui| {
                const MAX: usize = 100;
                for f in flags.iter().take(MAX) {
                    // A "word" can be a whole text without spaces: laid out in full every frame, it froze the page.
                    let (head, long) = head_chars(&f.word, 120);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
                        // Level with the word: the tags hung above its line.
                        ui.set_row_height(24.0);
                        let mut job = egui::text::LayoutJob::default();
                        // Every part centred: with the text at the bottom of the row, the tags hung above it.
                        let plain = egui::TextFormat { valign: egui::Align::Center, font_id: egui::FontId::monospace(14.0), color: p.fg, ..Default::default() };
                        let bad = egui::TextFormat { background: kit::RED.gamma_multiply(if p.dark { 0.3 } else { 0.18 }), ..plain.clone() };
                        let hid = egui::TextFormat { valign: egui::Align::Center, font_id: egui::FontId::monospace(10.5), color: kit::warn_text(p), background: AMBER.gamma_multiply(if p.dark { 0.25 } else { 0.16 }), ..Default::default() };
                        for c in head.chars() {
                            if is_hidden(c) {
                                job.append(&format!(" {} ", tag(c)), 0.0, hid.clone());
                            } else if !c.is_ascii() && confusable_latin(c).is_some() {
                                job.append(&c.to_string(), 0.0, bad.clone());
                            } else {
                                job.append(&c.to_string(), 0.0, plain.clone());
                            }
                        }
                        if long {
                            job.append("…", 0.0, plain);
                        }
                        ui.add(egui::Label::new(job).selectable(true));
                        if f.scripts.len() > 1 {
                            pill(ui, p, &f.scripts.join(" + "), kit::RED);
                        }
                        if f.hidden > 0 {
                            pill(ui, p, &tf(format!("{} ký tự ẩn", f.hidden)), AMBER);
                        }
                        let fakes: Vec<String> = f.fakes.iter().take(40).map(|(c, l)| format!("{c} {} → {l}", ucode(*c))).collect();
                        if !fakes.is_empty() {
                            let shown = fakes.iter().take(4).cloned().collect::<Vec<_>>().join(", ");
                            ui.label(RichText::new(shown).size(11.5).color(p.fg3)).on_hover_text(fakes.join("\n"));
                        }
                        let looks = format!("{}{}", skeleton(head), if long { "…" } else { "" });
                        ui.label(RichText::new(tf(format!("đọc thành “{looks}”"))).size(12.0).color(p.fg2));
                    });
                }
                if flags.len() > MAX {
                    ui.label(RichText::new(tf(format!("… và {} từ nữa", flags.len() - MAX))).size(11.5).color(p.fg3));
                }
            });
            ui.add_space(8.0);
        }
        card(ui, p, t("So sánh với một chuỗi khác"), |ui| {
            ui.label(RichText::new(t("Văn bản ở trên được so với chuỗi này: giống hệt, trông giống nhưng khác mã, hay khác hẳn.")).size(12.0).color(p.fg3));
            ui.add(egui::TextEdit::singleline(&mut self.cmp_b).align(egui::Align2::LEFT_CENTER).id_salt("tb-uni-cmp").font(egui::TextStyle::Monospace).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, 30.0)).hint_text(t("Dán chuỗi cần so, ví dụ paypal.com")));
            if self.cmp_b.is_empty() {
                return;
            }
            // Skeletons of both texts once per change, not on every frame.
            if self.cmp_cache.as_ref().is_none_or(|c| c.0 != self.an_gen || c.1 != self.cmp_b) {
                self.cmp_cache = Some((self.an_gen, self.cmp_b.clone(), compare(text, &self.cmp_b), char_diffs(text, &self.cmp_b, 30)));
            }
            let Some((same, diffs)) = self.cmp_cache.as_ref().map(|c| (c.2, c.3.clone())) else { return };
            ui.add_space(4.0);
            match same {
                Same::Identical => notice(ui, p, "ok", t("Giống hệt nhau, từng điểm mã."), kit::GREEN),
                Same::Confusable => notice(ui, p, "alert", t("Trông giống nhau nhưng KHÁC mã: một bên có chữ giả hoặc ký tự ẩn."), kit::RED),
                Same::Different => notice(ui, p, "info", t("Khác nhau thấy rõ."), p.fg2),
            }
            // Two texts with little in common: a list of their differences tells nothing.
            let more = diffs.len() >= 30;
            if !diffs.is_empty() && (!more || same == Same::Confusable) {
                ui.add_space(4.0);
                egui::Grid::new("tb-uni-cmp-diff").striped(true).num_columns(3).spacing(egui::vec2(16.0, 4.0)).show(ui, |ui| {
                    for h in [t("Vị trí"), t("Văn bản"), t("Chuỗi so")] {
                        ui.label(RichText::new(h).size(12.0).color(p.fg3));
                    }
                    ui.end_row();
                    let cell = |c: Option<char>| c.map(|c| format!("{}  {}", match glyph(c, odd(None, c, None)) { Glyph::Tag(s) | Glyph::Text(s) => s }, ucode(c))).unwrap_or_else(|| "—".into());
                    for (i, x, y) in diffs.into_iter().take(29) {
                        ui.label(RichText::new((i + 1).to_string()).size(12.0).color(p.fg3));
                        ui.label(RichText::new(cell(x)).monospace());
                        ui.label(RichText::new(cell(y)).monospace());
                        ui.end_row();
                    }
                });
                if more {
                    ui.label(RichText::new(t("… và còn nữa: chỉ hiện 29 chỗ khác đầu tiên")).size(11.5).color(p.fg3));
                }
            }
        });
        ui.add_space(8.0);
        card(ui, p, t("Dạng khung (skeleton)"), |ui| {
            let w = ui.available_width();
            ui.horizontal_top(|ui| {
                // The help wraps in what the copy button leaves: as one unwrapped line it pushed
                // the button past the right edge.
                ui.vertical(|ui| {
                    ui.set_max_width((w - 36.0).max(60.0));
                    ui.add(egui::Label::new(RichText::new(t("Bỏ ký tự ẩn, đổi chữ giả về Latin, đọc I/1 là l, 0 là o, rn là m: hai chuỗi cùng khung là dễ nhầm.")).size(12.0).color(p.fg3)).wrap());
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                        ui.ctx().copy_text(sk.clone());
                        kit::toast(ui.ctx(), kit::Kind::Ok, t("Đã sao chép"));
                    }
                });
            });
            let shown: String = sk.chars().take(PREVIEW_CHARS).collect();
            ui.add(egui::Label::new(RichText::new(shown).monospace()).wrap().selectable(true));
        });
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
                match glyph_drawn(ui, c, odd) {
                    Glyph::Tag(s) => {
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, s, egui::FontId::monospace(15.0), if odd.is_some() { kit::warn_text(p) } else { p.fg2 });
                    }
                    Glyph::Text(s) => {
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, s, egui::FontId::proportional(46.0), p.fg);
                    }
                }
                if resp.on_hover_text(t("Bấm để sao chép ký tự")).clicked() {
                    self.o.recent = push_recent(&self.o.recent, c);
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
                            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                            ui.label(RichText::new(t("Tách (NFD):")).size(12.5).color(p.fg2));
                            for x in d.chars() {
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
                        ui.label(RichText::new(tf(format!("Trông giống chữ Latin \"{l}\" ({}) nhưng là chữ khác", ucode(l)))).size(12.5).color(kit::warn_text(p)));
                    }
                    ui.add_space(2.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if kit::btn(ui, p, "copy", t("Sao chép ký tự")).clicked() {
                            self.o.recent = push_recent(&self.o.recent, c);
                            ctx.copy_text(c.to_string());
                            kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép ký tự"));
                        }
                        if let Some(n) = &nm {
                            if kit::btn(ui, p, "copy", t("Sao chép tên")).clicked() {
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

/// Every way to write `chars` in source code: (label, escaped text).
fn escape_rows(chars: &[char]) -> Vec<(&'static str, String)> {
    let mut rows: Vec<(&'static str, Esc)> = vec![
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
    rows.into_iter().map(|(label, e)| (label, escape_all(chars, e))).collect()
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
    /// Remove every occurrence of the row's char from the text (undoable).
    RemoveAll,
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
        let glyph = take(true, 80.0).unwrap_or(0.0);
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
        paint(self.glyph, one("Ký tự", "Character"));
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
        match glyph_drawn(ui, r.c, r.odd) {
            Glyph::Tag(s) => {
                paint_tag(&painter, p, at(self.glyph), s, r.odd.is_some());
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
            if ui.button(t("Xoá mọi lần xuất hiện khỏi văn bản")).on_hover_text(t("Có thể hoàn tác bằng nút Hoàn tác")).clicked() {
                act = Some(RowAction::RemoveAll);
                ui.close();
            }
        });
        act
    }
}

// ---------- widgets ----------

/// A character on a 44 px tile, its code and name on hover.
fn char_tile(ui: &mut egui::Ui, p: &Palette, c: char, name: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::click());
    let (h, _) = kit::anim(ui, &resp);
    ui.painter().rect(rect, 6.0, kit::mix(p.bg2, p.bg3, h), Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
    kit::focus_ring(ui, p, &resp, rect, 6.0);
    let s = match glyph_drawn(ui, c, odd(None, c, None)) {
        Glyph::Tag(s) | Glyph::Text(s) => s,
    };
    let size = if s.chars().count() > 2 { 10.5 } else { 22.0 };
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, s, egui::FontId::proportional(size), p.fg);
    resp.on_hover_text(format!("{}  {name}", ucode(c)))
}

/// The name of a char that cannot be seen ("NBSP") as a small tag; `at` is its left centre.
fn paint_tag(painter: &egui::Painter, p: &Palette, at: egui::Pos2, s: String, odd: bool) {
    let col = if odd { kit::warn_text(p) } else { p.fg2 };
    let g = painter.layout_no_wrap(s, egui::FontId::monospace(10.5), col);
    let r = egui::Rect::from_min_size(at - Vec2::new(0.0, 9.0), Vec2::new(g.size().x + 10.0, 18.0));
    painter.rect_filled(r, 4.0, if odd { AMBER.gamma_multiply(if p.dark { 0.22 } else { 0.14 }) } else { p.bg3 });
    painter.galley(r.min + Vec2::new(5.0, (18.0 - g.size().y) / 2.0), g, col);
}

fn readable(c: Color32, p: &Palette) -> Color32 {
    crate::theme::readable(c, p.bg, p.fg, 4.5)
}

/// A rounded tag of exactly its text's size. Not a Frame with a label: in a wrapping row the label
/// inside wrapped in what was left of the row, down to one character per line in a narrow window.
fn tag_box(ui: &mut egui::Ui, text: &str, font: egui::FontId, fg: Color32, fill: Color32, pad: Vec2, sense: Sense) -> egui::Response {
    let g = ui.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font, fg));
    let (rect, resp) = ui.allocate_exact_size(g.size() + pad * 2.0, sense);
    ui.painter().rect_filled(rect, 10.0, fill);
    ui.painter().galley(rect.min + pad, g, fg);
    resp.widget_info(|| egui::WidgetInfo::labeled(if sense.senses_click() { egui::Role::Button } else { egui::Role::Label }, true, text));
    resp
}

/// A small count chip; `color` makes it a clickable warning.
fn chip(ui: &mut egui::Ui, p: &Palette, text: &str, tip: &str, color: Option<Color32>) -> egui::Response {
    let (fill, fg) = match color {
        Some(c) => (c.gamma_multiply(if p.dark { 0.22 } else { 0.13 }), readable(c, p)),
        None => (p.bg2, p.fg2),
    };
    let resp = tag_box(ui, text, egui::FontId::proportional(12.0), fg, fill, egui::vec2(9.0, 4.0), if color.is_some() { Sense::click() } else { Sense::hover() });
    if color.is_some() {
        kit::focus_ring(ui, p, &resp, resp.rect, 10.0);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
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
    let fill = color.gamma_multiply(if p.dark { 0.2 } else { 0.12 });
    tag_box(ui, text, egui::FontId::new(11.5, crate::theme::semibold()), readable(color, p), fill, egui::vec2(8.0, 1.0), Sense::hover());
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
        // Label, value and button in one row that starts at its full height: in a nested
        // right-to-left layout the value sat a pixel higher than its label.
        ui.spacing_mut().interact_size.y = 30.0;
        ui.horizontal(|ui| {
            let lw = if ui.available_width() > 520.0 { 210.0 } else { 120.0 };
            let vw = (ui.available_width() - lw - 24.0 - ui.spacing().item_spacing.x * 2.0).max(40.0);
            let col = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(egui::vec2(lw, 30.0), col, |ui| {
                ui.set_min_width(lw);
                ui.add(egui::Label::new(RichText::new(label).size(12.5).color(p.fg2)).truncate());
            });
            ui.allocate_ui_with_layout(egui::vec2(vw, 30.0), col, |ui| {
                ui.set_width(vw);
                let (head, more) = head_chars(value, ESC_SHOWN);
                let shown = if more { format!("{head}…") } else { head.to_string() };
                let r = ui.add(egui::Label::new(RichText::new(shown).monospace().size(12.5)).wrap().selectable(true));
                if more {
                    r.on_hover_text(tf(format!("Chỉ hiện phần đầu; nút sao chép lấy đủ {} ký tự", value.chars().count())));
                }
            });
            if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                ctx.copy_text(value.to_string());
                kit::toast(&ctx, kit::Kind::Ok, tf(format!("Đã sao chép {label}")));
            }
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
    match glyph_drawn(ui, c, odd) {
        Glyph::Tag(s) => paint_tag(ui.painter(), p, egui::pos2(rect.left() + 6.0, y), s, odd.is_some()),
        Glyph::Text(s) => {
            ui.painter().text(egui::pos2(rect.left() + 8.0, y), egui::Align2::LEFT_CENTER, s, egui::FontId::proportional(15.0), if odd.is_some() { kit::warn_text(p) } else { p.fg });
        }
    }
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
    // Taller lines: the highlights of one line touched those of the next.
    let plain = egui::TextFormat { valign: egui::Align::Center, line_height: Some(20.0), font_id: egui::FontId::monospace(13.0), color: p.fg, ..Default::default() };
    let col = kit::warn_text(p);
    let mark = egui::TextFormat { valign: egui::Align::Center, font_id: egui::FontId::monospace(10.5), color: col, background: AMBER.gamma_multiply(if p.dark { 0.25 } else { 0.16 }), ..Default::default() };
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

    #[test]
    fn a_panicking_job_frees_the_worker() {
        let mut n: Newest<u64> = Newest::new();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        assert!(n.start(3, || -> u64 { panic!("boom") }, move || tx.send(()).unwrap()));
        rx.recv().unwrap();
        assert_eq!(n.poll(3), None);
        assert!(!n.running());
        assert_eq!(n.take_failed(), Some(3));
        assert_eq!(n.take_failed(), None);
        // The next job runs normally.
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        assert!(n.start(4, || 40, move || tx.send(()).unwrap()));
        rx.recv().unwrap();
        assert_eq!(n.poll(4), Some(40));
    }

    #[test]
    fn graphemes_follow_more_rules() {
        // Decomposed Hangul jamo make one syllable each; a precomposed syllable is one.
        assert_eq!(grapheme_count("\u{1112}\u{1161}\u{11AB}\u{1100}\u{1173}\u{11AF}"), 2);
        assert_eq!(grapheme_count("한글"), 2);
        // A joiner glues emoji, not letters; a mark after a line break stands alone.
        assert_eq!(grapheme_count("a\u{200D}b"), 2);
        assert_eq!(grapheme_count("\u{2764}\u{FE0F}\u{200D}\u{1F525}"), 1);
        assert_eq!(grapheme_count("\n\u{301}"), 2);
        // Lazy: the spans iterator and the count agree.
        let s = "👨\u{200D}👩\u{200D}👧🇻🇳🇺🇸🇻\u{1100}\u{1161}x\r\n";
        assert_eq!(graphemes(s).count(), grapheme_count(s));
        assert_eq!(graphemes(s).map(|r| r.len()).sum::<usize>(), s.len());
    }

    #[test]
    fn cluster_codes_are_capped() {
        assert_eq!(cluster_codes(&['e', '\u{301}'], 2), "U+0065 U+0301");
        assert_eq!(cluster_codes(&['a', '\u{301}'], 5000), "U+0061 U+0301 +4998");
        assert_eq!(cluster_codes(&[], 0), "");
        // A huge "zalgo" cluster is still one visible character.
        let z: String = std::iter::once('a').chain(std::iter::repeat_n('\u{301}', 5000)).chain(std::iter::once('b')).collect();
        assert_eq!(grapheme_count(&z), 2);
    }

    #[test]
    fn long_runs_of_marks_normalize_quickly() {
        // Alternating classes 230 / 220: the old insertion sort was quadratic on this.
        let s: String = std::iter::once('a').chain((0..200_000).map(|i| if i % 2 == 0 { '\u{301}' } else { '\u{323}' })).collect();
        let t0 = std::time::Instant::now();
        let d = to_nfd(&s);
        assert!(t0.elapsed() < std::time::Duration::from_secs(5));
        let cs: Vec<char> = d.chars().collect();
        // Canonical order: every 220 before every 230, each class in its original order.
        assert!(cs[1..100_001].iter().all(|&c| c == '\u{323}'));
        assert!(cs[100_001..].iter().all(|&c| c == '\u{301}'));
        // a + dot below composes to ạ; nothing composes with ạ after that.
        assert_eq!(to_nfc(&s).chars().count(), s.chars().count() - 1);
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
        assert_eq!(word_count("sửa\u{AD}chữa \u{200E}x\u{2060}y\u{FEFF}"), 2);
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
    fn lookup_reads_byte_and_unit_lists() {
        // A single letter or digit is itself, not a one-digit code.
        assert_eq!(parse_lookup("a"), Ok(vec!['a']));
        assert_eq!(parse_lookup("7"), Ok(vec!['7']));
        assert_eq!(parse_lookup("a b"), Ok(vec!['a', 'b']));
        // The UTF-8 and UTF-16 columns of the table read back as the character.
        for c in ['é', 'ạ', '😀', 'A'] {
            assert_eq!(parse_lookup(&utf8_hex(c)), Ok(vec![c]), "{c}");
            assert_eq!(parse_lookup(&utf16_hex(c)), Ok(vec![c]), "{c}");
        }
        assert_eq!(parse_lookup("E9"), Ok(vec!['é']));
        assert_eq!(parse_lookup("C3 A9 41"), Ok(vec!['é', 'A']));
        // Not UTF-8: code points as before.
        assert_eq!(parse_lookup("E9 41"), Ok(vec!['é', 'A']));
        assert_eq!(parse_lookup("1EA1 20AC"), Ok(vec!['ạ', '€']));
        // A lone surrogate is an error.
        assert!(parse_lookup("D83D 0041").is_err());
        assert!(parse_lookup("DE00").is_err());
    }

    #[test]
    fn chars_are_removed() {
        assert_eq!(remove_char("a\u{200B}b\u{200B}", '\u{200B}'), ("ab".to_string(), 2));
        assert_eq!(remove_char("abc", 'x'), ("abc".to_string(), 0));
        assert_eq!(remove_char("", 'x'), (String::new(), 0));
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
    fn save_debounce_timing() {
        let t0 = std::time::Instant::now();
        assert_eq!(save_wait(t0, t0), Some(SAVE_DEBOUNCE));
        assert_eq!(save_wait(t0, t0 + std::time::Duration::from_millis(300)), Some(SAVE_DEBOUNCE - std::time::Duration::from_millis(300)));
        assert_eq!(save_wait(t0, t0 + SAVE_DEBOUNCE), None);
        assert_eq!(save_wait(t0 + SAVE_DEBOUNCE, t0), Some(SAVE_DEBOUNCE));
    }

    #[test]
    fn recent_characters() {
        assert_eq!(push_recent("", '₫'), "₫");
        assert_eq!(push_recent("ab₫", '₫'), "₫ab");
        let full: String = (0..RECENT_MAX as u32).filter_map(|i| char::from_u32(0x4E00 + i)).collect();
        let next = push_recent(&full, 'x');
        assert_eq!((next.chars().count(), next.chars().next()), (RECENT_MAX, Some('x')));
    }

    #[test]
    fn input_box_follows_its_text() {
        assert_eq!(input_height(2, 60, 100, 220.0), 76.0);
        assert_eq!(input_height(6, 60, 100, 220.0), 120.0);
        assert_eq!(input_height(1, 100_000, 100, 220.0), 220.0);
        assert_eq!(input_height(50, 0, 0, 40.0), 76.0);
    }

    #[test]
    fn a_run_of_lookalikes_is_fake_as_a_whole() {
        let look = |s: &str| odds(&s.chars().collect::<Vec<_>>()).iter().filter(|k| **k == Some(Odd::Lookalike)).count();
        // Five Cyrillic letters, then a Latin "l".
        let fake = "\u{440}\u{430}\u{443}\u{440}\u{430}l";
        assert_eq!(look(fake), 5);
        assert_eq!(clean(fake, &CleanOpts { lookalikes: true, ..CleanOpts::default() }), ("paypal".to_string(), 5));
        assert_eq!(stats(fake).odd_of(Odd::Lookalike), 5);
        // Russian on its own is left alone; glued to Latin only the letter that touches it stands out.
        assert_eq!(look("\u{440}\u{430}\u{443}"), 0);
        assert_eq!(look("xМосква"), 1);
    }

    #[test]
    fn trailing_spaces_are_counted_as_cleaned() {
        for s in ["x \t\ny  ", "a \r\nb", "", "  \n", "plain"] {
            let o = CleanOpts { trailing: true, ..CleanOpts::default() };
            assert_eq!(trailing_count(s), clean(s, &o).1, "{s:?}");
        }
        assert_eq!(trailing_count("x \t\ny  "), 4);
    }

    #[test]
    fn differences_are_aligned() {
        assert_eq!(char_diffs("pay\u{200B}pal", "paypal", 10), vec![(3, Some('\u{200B}'), None)]);
        assert_eq!(char_diffs("paypal", "\u{FEFF}paypal", 10), vec![(0, None, Some('\u{FEFF}'))]);
        assert_eq!(char_diffs("a1b2c", "a3b4c", 10), vec![(1, Some('1'), Some('3')), (3, Some('2'), Some('4'))]);
        assert_eq!(char_diffs("a1b2c", "a3b4c", 1).len(), 1);
        assert!(char_diffs("same", "same", 10).is_empty());
        assert_eq!(char_diffs("", "ab", 10).len(), 2);
        // Too long to align: still finds the changes in place.
        let (a, b) = (format!("x{}x", "a".repeat(2000)), format!("y{}y", "a".repeat(2000)));
        assert_eq!(char_diffs(&a, &b, 10), vec![(0, Some('x'), Some('y')), (2001, Some('x'), Some('y'))]);
    }

    #[test]
    fn emoji_selectors_hide_nothing() {
        assert!(confusable_words("1\u{FE0F}\u{20E3} step").is_empty());
        assert!(confusable_words("❤\u{FE0F}abc").is_empty());
        assert_eq!(confusable_words("ab\u{FE0F}c").len(), 1);
    }

    #[test]
    fn hidden_tag_characters_are_found() {
        let hide = |s: &str| s.chars().filter_map(|c| char::from_u32(0xE0000 + c as u32)).collect::<String>();
        let s = format!("hi{}", hide("secret"));
        assert_eq!(analyze(&s).stats.odd_of(Odd::Invisible), 6);
        assert_eq!(clean(&s, &CleanOpts::default()), ("hi".to_string(), 6));
        assert_eq!(confusable_words(&s).len(), 1);
        // The flag of England is made of them and stays whole; text hidden behind a flag does not.
        let flag = format!("\u{1F3F4}{}\u{E007F}", hide("gbeng"));
        assert_eq!(clean(&flag, &CleanOpts::default()), (flag.clone(), 0));
        assert!(confusable_words(&format!("{flag}abc")).is_empty());
        let s = format!("\u{1F3F4}{}", hide("a long message"));
        assert_eq!(clean(&s, &CleanOpts::default()).0, "\u{1F3F4}");
    }

    #[test]
    fn ordinary_words_are_not_suspicious() {
        // Fullwidth punctuation, PDF ligatures, phonetics, modifier letters, superscripts, kana.
        for s in ["你好，world！很好", "ABC，DEF。", "o\u{FB03}ce \u{FB01}le", "f\u{259}\u{2C8}n\u{25B}t\u{26A}k", "Hawai\u{2BB}i", "x\u{207F}", "PC\u{FF76}\u{FF85}", "人々のPC"] {
            assert!(confusable_words(s).is_empty(), "{s:?} {:?}", confusable_words(s));
        }
        // Fullwidth letters still are.
        assert_eq!(confusable_words("\u{FF50}aypal").len(), 1);
    }

    #[test]
    fn separators_can_be_looked_up() {
        assert_eq!(parse_lookup(","), Ok(vec![',']));
        assert_eq!(parse_lookup(" "), Ok(vec![' ']));
        assert_eq!(parse_lookup("\u{A0}"), Ok(vec!['\u{A0}']));
        assert_eq!(parse_lookup("a\u{3000}b c"), Ok(vec!['a', '\u{3000}', 'b', 'c']));
        assert_eq!(parse_lookup("41, 42,"), Ok(vec!['A', 'B']));
    }

    #[test]
    fn table_copy_keeps_its_cells() {
        let a = analyze("\"p\u{430}y");
        let tsv = rows_tsv(&build_rows(&a, Filter::All, false), false);
        let cells: Vec<&str> = tsv.lines().skip(1).filter_map(|l| l.split('\t').nth(1)).collect();
        assert_eq!(cells, vec!["\"\"\"\"", "p", "\u{430}", "y"]);
    }

    #[test]
    fn undo_keeps_what_was_typed_since() {
        let mut s = State::default();
        s.input = "new".into();
        s.undo = Some("old".into());
        s.undo();
        assert_eq!((s.input.as_str(), s.undo.as_deref()), ("old", Some("new")));
        s.undo();
        assert_eq!((s.input.as_str(), s.undo.as_deref()), ("new", Some("old")));
        s.input.clear();
        s.undo();
        assert_eq!((s.input.as_str(), s.undo.as_deref()), ("old", None));
    }

    #[test]
    fn opts_roundtrip() {
        let o = Opts { tab: Tab::Viet, dedup: true, ..Opts::default() };
        let back: Opts = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
        let old: Opts = serde_json::from_str("{\"tab\":\"Lookup\"}").unwrap();
        assert_eq!(old.tab, Tab::Lookup);
        assert!(old.clean.invisible);
        assert_eq!((old.cut_limit, old.cut_unit), (280, LenUnit::Graphemes));
        let o = Opts { tab: Tab::Confuse, cut_limit: 5, cut_unit: LenUnit::Utf16, ..Opts::default() };
        let back: Opts = serde_json::from_str(&serde_json::to_string(&o).unwrap()).unwrap();
        assert_eq!(back, o);
    }

    #[test]
    fn grapheme_spans_match_the_count() {
        for s in ["", "abc", "Tie\u{0302}\u{0301}ng", "👍🏽 🇻🇳🇺🇸", "👨\u{200D}👩\u{200D}👧!", "a\r\nb", SAMPLE, "e\u{301}\u{323}x"] {
            let spans = grapheme_spans(s);
            assert_eq!(spans.len(), grapheme_count(s), "{s:?}");
            // The spans tile the text.
            let mut at = 0;
            for r in &spans {
                assert_eq!(r.start, at);
                at = r.end;
            }
            assert_eq!(at, s.len());
        }
        let s = "Tie\u{0302}\u{0301}ng";
        let parts: Vec<&str> = grapheme_spans(s).into_iter().map(|r| &s[r]).collect();
        assert_eq!(parts, vec!["T", "i", "e\u{0302}\u{0301}", "n", "g"]);
    }

    #[test]
    fn lengths_and_cuts() {
        let s = "a👍🏽é\u{301}"; // a, thumbs up + skin tone, e + acute (decomposed é is 'é' + extra acute here)
        assert_eq!(len_in(s, LenUnit::Graphemes), 3);
        assert_eq!(len_in(s, LenUnit::Chars), 5);
        assert_eq!(len_in(s, LenUnit::Utf16), 7);
        assert_eq!(len_in(s, LenUnit::Utf8), 1 + 8 + 2 + 2);
        // Two UTF-16 units would split the thumbs up's surrogate pair: stop before it.
        let c = cut_to(s, 2, LenUnit::Utf16);
        assert_eq!((c.safe, c.cut, c.naive_breaks), ("a", true, true));
        // Five units fit "a" + the whole emoji exactly.
        let c = cut_to(s, 5, LenUnit::Utf16);
        assert_eq!((c.safe, c.naive_breaks), ("a👍🏽", false));
        let c = cut_to(s, 2, LenUnit::Graphemes);
        assert_eq!((c.safe, c.naive_breaks), ("a👍🏽", false));
        // Four code points would cut the acute off the é.
        let c = cut_to(s, 4, LenUnit::Chars);
        assert_eq!((c.safe, c.naive_breaks), ("a👍🏽", true));
        let c = cut_to(s, 3, LenUnit::Utf8);
        assert_eq!((c.safe, c.naive_breaks), ("a", true));
        let c = cut_to(s, 100, LenUnit::Utf8);
        assert_eq!((c.safe, c.cut, c.naive_breaks), (s, false, false));
        assert_eq!(cut_to("", 0, LenUnit::Chars).safe, "");
        assert_eq!(cut_to("abc", 0, LenUnit::Chars), Cut { safe: "", cut: true, naive_breaks: false });
    }

    #[test]
    fn confusables() {
        assert_eq!(confusable_latin('а'), Some('a'));
        assert_eq!(confusable_latin('Ａ'), Some('A'));
        assert_eq!(confusable_latin('𝐀'), Some('A'));
        assert_eq!(confusable_latin('𝐚'), Some('a'));
        assert_eq!(confusable_latin('𝟎'), Some('0'));
        assert_eq!(confusable_latin('\u{212A}'), Some('K'));
        assert_eq!(confusable_latin('a'), None);
        assert_eq!(confusable_latin('ệ'), None);
        assert_eq!(skeleton("pаypal"), skeleton("paypal"));
        assert_eq!(skeleton("PAYPAL"), "paypal");
        assert_eq!(skeleton("paypa1"), skeleton("paypal"));
        assert_eq!(skeleton("rnicrosoft"), skeleton("microsoft"));
        assert_eq!(skeleton("goo\u{200B}gle"), "google");
        assert_eq!(skeleton("g0\u{043E}gle"), "google");
        assert_ne!(skeleton("việt"), skeleton("viet"));
        assert_eq!(compare("paypal", "paypal"), Same::Identical);
        assert_eq!(compare("paypal", "pаypal"), Same::Confusable);
        assert_eq!(compare("paypal", "ebay"), Same::Different);
        assert_eq!(char_diffs("pаypal", "paypal", 10), vec![(1, Some('а'), Some('a'))]);
        assert_eq!(char_diffs("ab", "abc", 10), vec![(2, None, Some('c'))]);
        assert_eq!(scripts("Pаypal"), vec!["Latin", "Cyrillic"]);
        assert_eq!(scripts("Tiếng Việt 123"), vec!["Latin"]);
    }

    #[test]
    fn suspicious_words() {
        let f = confusable_words("Login at pаypal.com or Пример and Tiếng Việt");
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].word, "pаypal");
        assert_eq!(f[0].scripts, vec!["Latin", "Cyrillic"]);
        assert_eq!(f[0].fakes, vec![('а', 'a')]);
        assert_eq!(f[0].at, 9);
        // A word wholly of Latin look-alikes, next to Latin text.
        let f = confusable_words("visit \u{0430}\u{0440}\u{0440}\u{04CF}\u{0435} now");
        assert_eq!(f.len(), 1);
        assert_eq!(skeleton(&f[0].word), "apple");
        // Plain Russian alone, Japanese and Vietnamese are fine.
        assert!(confusable_words("Пример текста").is_empty());
        assert!(confusable_words("漢字とかな、カタカナ").is_empty());
        assert!(confusable_words("Tiếng Việt có dấu").is_empty());
        // A zero-width space inside a word.
        let f = confusable_words("pass\u{200B}word ok");
        assert_eq!((f.len(), f[0].hidden), (1, 1));
        // Emoji sequences are not words.
        assert!(confusable_words("👨\u{200D}👩\u{200D}👧 ❤\u{FE0F}").is_empty());
    }

    #[test]
    fn long_values_show_their_head() {
        assert_eq!(head_chars("abc", 3), ("abc", false));
        assert_eq!(head_chars("abcd", 3), ("abc", true));
        // A decomposed letter is kept whole: "e" + two marks is 3 code points.
        let s = "ae\u{323}\u{302}b";
        assert_eq!(head_chars(s, 3), ("a", true));
        assert_eq!(head_chars(s, 4), ("ae\u{323}\u{302}", true));
        assert_eq!(head_chars(s, 5), (s, false));
        // Counted in code points, not bytes: a precomposed "ệ" is 3 bytes.
        assert_eq!(head_chars("ệệ", 1), ("ệ", true));
        assert_eq!(head_chars("ệệ", 2), ("ệệ", false));
        let rows = escape_rows(&['&']);
        assert!(rows.iter().any(|r| r.1 == "&amp;"));
        assert_eq!(rows.iter().find(|r| r.0 == "Unicode").map(|r| r.1.as_str()), Some("U+0026"));
    }

    #[test]
    fn emoji_and_flag_letters_have_names() {
        assert_eq!(name('\u{1F600}').as_deref(), Some("GRINNING FACE"));
        assert_eq!(name('\u{1F1FB}').as_deref(), Some("REGIONAL INDICATOR SYMBOL LETTER V"));
        assert_eq!(name('\u{1F1FF}').as_deref(), Some("REGIONAL INDICATOR SYMBOL LETTER Z"));
        assert_eq!(name('\u{E000}'), None);
    }

    #[test]
    fn name_search() {
        let r = search_names("latin small letter a", 5);
        assert_eq!(r.first().map(|x| x.0), Some('a'));
        let r = search_names("e circumflex dot below", 10);
        assert!(r.iter().any(|x| x.0 == 'ệ'), "{r:?}");
        assert!(search_names("heart", 50).iter().any(|x| x.0 == '\u{2764}'));
        assert!(search_names("tim", 50).iter().any(|x| x.0 == '\u{2764}'));
        assert!(search_names("dong", 10).iter().any(|x| x.0 == '₫'));
        assert!(search_names("zero width", 10).iter().any(|x| x.0 == '\u{200B}'));
        assert!(search_names("", 10).is_empty());
        assert!(search_names("qqqqzzzz", 10).is_empty());
        assert_eq!(search_names("arrow", 3).len(), 3);
        // Every named entry is a real, distinct character.
        let mut seen = std::collections::HashSet::new();
        for &(u, n, _) in NAMED {
            assert!(char::from_u32(u).is_some(), "{u:X}");
            assert!(seen.insert(u), "duplicate {u:X} {n}");
        }
    }
}
