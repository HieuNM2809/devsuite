//! Toolbox page "Đổi đơn vị": a unit converter. Pick a category (data size, data rate, time,
//! length, mass, temperature, area, volume, speed, CSS, angle, pressure, energy, power, frequency), type
//! a value in any unit and every other unit of the category follows live. A quick box reads
//! free text like "5 GiB in MB", "72 F to C", "1.5h in min", "5 ft 11 in to cm" or "5 GB at 100 Mbps" (download
//! time). Conversions can be pinned to the top of the page, each with its own value; the quick box
//! remembers what was typed (Ctrl+K focuses it). The last category, the value of each category,
//! the pins, the history and the settings are kept in native-tb-units.json (never written in a
//! screenshot run).

use crate::i18n::{t, tf};
use crate::kit;
use crate::tb_calc::engine::{arith, WHOLE_EXACT};
use crate::tb_calc::{keep_together, seg_w, text_w};
use crate::theme::Palette;
use eframe::egui::{self, vec2, RichText, Sense, Stroke};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

// ==== model: pure conversion maths and parsing, no egui (unit-tested below) ====

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Cat {
    Data,
    Rate,
    Time,
    Length,
    Mass,
    Temp,
    Area,
    Volume,
    Speed,
    Css,
    Angle,
    Pressure,
    Energy,
    Power,
    Freq,
}

/// Every category, in list order (also the order ambiguous unit names are resolved in).
pub const CATS: [Cat; 15] = [
    Cat::Data,
    Cat::Rate,
    Cat::Time,
    Cat::Length,
    Cat::Mass,
    Cat::Temp,
    Cat::Area,
    Cat::Volume,
    Cat::Speed,
    Cat::Css,
    Cat::Angle,
    Cat::Pressure,
    Cat::Energy,
    Cat::Power,
    Cat::Freq,
];

/// One unit: its symbol, its (Vietnamese) name, how many base units one of it is, and the other
/// spellings the quick box accepts. Temperature and the relative CSS units ignore `factor`.
pub struct Unit {
    pub sym: &'static str,
    pub name: &'static str,
    pub factor: f64,
    pub aliases: &'static [&'static str],
}

const fn u(sym: &'static str, name: &'static str, factor: f64, aliases: &'static [&'static str]) -> Unit {
    Unit { sym, name, factor, aliases }
}

const KI: f64 = 1024.0;

// Base: byte.
static DATA: [Unit; 18] = [
    u("B", "Byte", 1.0, &["byte", "bytes"]),
    u("kB", "Kilobyte", 1e3, &["KB", "kilobyte", "kilobytes"]),
    u("MB", "Megabyte", 1e6, &["megabyte", "megabytes"]),
    u("GB", "Gigabyte", 1e9, &["gigabyte", "gigabytes"]),
    u("TB", "Terabyte", 1e12, &["terabyte", "terabytes"]),
    u("PB", "Petabyte", 1e15, &["petabyte", "petabytes"]),
    u("EB", "Exabyte", 1e18, &["exabyte", "exabytes"]),
    u("KiB", "Kibibyte", KI, &["kibibyte", "kibibytes"]),
    u("MiB", "Mebibyte", KI * KI, &["mebibyte", "mebibytes"]),
    u("GiB", "Gibibyte", KI * KI * KI, &["gibibyte", "gibibytes"]),
    u("TiB", "Tebibyte", KI * KI * KI * KI, &["tebibyte", "tebibytes"]),
    u("PiB", "Pebibyte", KI * KI * KI * KI * KI, &["pebibyte", "pebibytes"]),
    u("EiB", "Exbibyte", KI * KI * KI * KI * KI * KI, &["exbibyte", "exbibytes"]),
    u("bit", "Bit", 0.125, &["b", "bits"]),
    u("kbit", "Kilobit", 125.0, &["Kb", "kilobit", "kilobits"]),
    u("Mbit", "Megabit", 125e3, &["Mb", "megabit", "megabits"]),
    u("Gbit", "Gigabit", 125e6, &["Gb", "gigabit", "gigabits"]),
    u("Tbit", "Terabit", 125e9, &["Tb", "terabit", "terabits"]),
];

// Base: bit per second.
static RATE: [Unit; 12] = [
    u("bps", "Bit/giây", 1.0, &["bit/s", "b/s"]),
    u("kbps", "Kilobit/giây", 1e3, &["Kbps", "kbit/s", "kb/s", "Kb/s"]),
    u("Mbps", "Megabit/giây", 1e6, &["Mbit/s", "Mb/s"]),
    u("Gbps", "Gigabit/giây", 1e9, &["Gbit/s", "Gb/s"]),
    u("Tbps", "Terabit/giây", 1e12, &["Tbit/s", "Tb/s"]),
    u("B/s", "Byte/giây", 8.0, &["Bps", "byte/s"]),
    u("kB/s", "Kilobyte/giây", 8e3, &["KB/s", "kBps", "KBps"]),
    u("MB/s", "Megabyte/giây", 8e6, &["MBps"]),
    u("GB/s", "Gigabyte/giây", 8e9, &["GBps"]),
    u("KiB/s", "Kibibyte/giây", 8.0 * KI, &["KiBps"]),
    u("MiB/s", "Mebibyte/giây", 8.0 * KI * KI, &["MiBps"]),
    u("GiB/s", "Gibibyte/giây", 8.0 * KI * KI * KI, &["GiBps"]),
];

// Base: second. A month and a year are Gregorian averages (30.436875 and 365.2425 days).
static TIME: [Unit; 10] = [
    u("ns", "Nano giây", 1e-9, &["nanosecond", "nanoseconds"]),
    u("µs", "Micro giây", 1e-6, &["μs", "us", "microsecond", "microseconds"]),
    u("ms", "Mili giây", 1e-3, &["millisecond", "milliseconds"]),
    u("s", "Giây", 1.0, &["sec", "secs", "second", "seconds", "giây"]),
    u("min", "Phút", 60.0, &["m", "mins", "minute", "minutes", "phút"]),
    u("h", "Giờ", 3600.0, &["hr", "hrs", "hour", "hours", "giờ"]),
    u("d", "Ngày", 86400.0, &["day", "days", "ngày"]),
    u("wk", "Tuần", 604800.0, &["w", "week", "weeks", "tuần"]),
    u("mo", "Tháng (trung bình)", 2_629_746.0, &["month", "months", "tháng"]),
    u("yr", "Năm (trung bình)", 31_556_952.0, &["y", "year", "years", "năm"]),
];

// Base: metre.
static LENGTH: [Unit; 11] = [
    u("nm", "Nanomét", 1e-9, &["nanometer", "nanometre"]),
    u("µm", "Micromét", 1e-6, &["μm", "um", "micron", "micrometer"]),
    u("mm", "Milimét", 1e-3, &["millimeter", "millimetre"]),
    u("cm", "Xentimét", 1e-2, &["centimeter", "centimetre"]),
    u("m", "Mét", 1.0, &["meter", "metre", "meters", "metres", "mét"]),
    u("km", "Kilômét", 1e3, &["kilometer", "kilometre", "kilometers"]),
    u("in", "Inch", 0.0254, &["inch", "inches", "\""]),
    u("ft", "Foot", 0.3048, &["foot", "feet", "'"]),
    u("yd", "Yard", 0.9144, &["yard", "yards"]),
    u("mi", "Dặm", 1609.344, &["mile", "miles", "dặm"]),
    u("nmi", "Hải lý", 1852.0, &["NM", "nautical mile", "nautical miles", "hải lý"]),
];

// Base: kilogram.
static MASS: [Unit; 12] = [
    u("µg", "Micrôgam", 1e-9, &["μg", "ug", "mcg", "microgram", "micrograms"]),
    u("mg", "Miligam", 1e-6, &["milligram", "milligrams"]),
    u("g", "Gam", 1e-3, &["gram", "grams", "gr"]),
    u("lạng", "Lạng (100 g)", 0.1, &["lang"]),
    u("kg", "Kilôgam", 1.0, &["kilo", "kilos", "kilogram", "kilograms", "ký", "cân"]),
    u("t", "Tấn", 1000.0, &["ton", "tons", "tonne", "tonnes", "tấn"]),
    u("oz", "Ounce", 0.028_349_523_125, &["ounce", "ounces"]),
    u("lb", "Pound", 0.453_592_37, &["lbs", "pound", "pounds"]),
    u("st", "Stone", 6.350_293_18, &["stone", "stones"]),
    u("ct", "Cara (0,2 g)", 0.000_2, &["carat", "carats", "cara"]),
    u("chỉ", "Chỉ vàng (3,75 g)", 0.003_75, &["chi"]),
    u("lượng", "Lượng vàng (37,5 g)", 0.037_5, &["cây", "luong"]),
];

// Base: kelvin (see `to_base`).
static TEMP: [Unit; 4] = [
    u("°C", "Độ C", 0.0, &["C", "c", "℃", "degC", "celsius", "độ C"]),
    u("°F", "Độ F", 0.0, &["F", "f", "℉", "degF", "fahrenheit", "độ F"]),
    u("K", "Kelvin", 0.0, &["k", "kelvin"]),
    u("°R", "Độ Rankine", 0.0, &["R", "rankine"]),
];

// Base: square metre.
static AREA: [Unit; 10] = [
    u("mm²", "Milimét vuông", 1e-6, &["mm2", "mm^2", "sq mm"]),
    u("cm²", "Xentimét vuông", 1e-4, &["cm2", "cm^2", "sq cm"]),
    u("m²", "Mét vuông", 1.0, &["m2", "m^2", "sqm", "sq m"]),
    u("ha", "Héc-ta", 1e4, &["hectare", "hectares", "hecta"]),
    u("km²", "Kilômét vuông", 1e6, &["km2", "km^2", "sq km"]),
    u("in²", "Inch vuông", 0.000_645_16, &["in2", "in^2", "sq in"]),
    u("ft²", "Foot vuông", 0.092_903_04, &["ft2", "ft^2", "sq ft", "sqft"]),
    u("yd²", "Yard vuông", 0.836_127_36, &["yd2", "yd^2", "sq yd"]),
    u("ac", "Mẫu Anh (acre)", 4046.856_422_4, &["acre", "acres"]),
    u("mi²", "Dặm vuông", 2_589_988.110_336, &["mi2", "mi^2", "sq mi"]),
];

// Base: litre. The cups, pints, quarts and gallons are US, but for the imperial gallon.
static VOLUME: [Unit; 11] = [
    u("mL", "Mililít", 1e-3, &["ml", "cc", "cm3", "cm³", "millilitre", "milliliter"]),
    u("L", "Lít", 1.0, &["l", "litre", "liter", "litres", "liters", "lít"]),
    u("m³", "Mét khối", 1e3, &["m3", "m^3", "khối"]),
    u("tsp", "Thìa cà phê (US)", 0.004_928_921_593_75, &["teaspoon", "teaspoons"]),
    u("tbsp", "Thìa canh (US)", 0.014_786_764_781_25, &["tablespoon", "tablespoons"]),
    u("fl oz", "Ounce chất lỏng (US)", 0.029_573_529_562_5, &["floz", "fl. oz", "fluid ounce"]),
    u("cup", "Cốc (US)", 0.236_588_236_5, &["cups"]),
    u("pt", "Pint (US)", 0.473_176_473, &["pint", "pints"]),
    u("qt", "Quart (US)", 0.946_352_946, &["quart", "quarts"]),
    u("gal", "Gallon (US)", 3.785_411_784, &["gallon", "gallons", "US gal"]),
    u("imp gal", "Gallon (Anh)", 4.546_09, &["UK gal", "imperial gallon"]),
];

// Base: metre per second.
static SPEED: [Unit; 5] = [
    u("m/s", "Mét/giây", 1.0, &["mps"]),
    u("km/h", "Kilômét/giờ", 1.0 / 3.6, &["kph", "kmh", "km/hr"]),
    u("mph", "Dặm/giờ", 0.447_04, &["mi/h"]),
    u("kn", "Hải lý/giờ (knot)", 1852.0 / 3600.0, &["kt", "knot", "knots"]),
    u("ft/s", "Foot/giây", 0.3048, &["fps"]),
];

// Base: CSS pixel. rem, em, %, vw and vh follow the page's settings (`CssCtx`).
static CSS: [Unit; 11] = [
    u("px", "Pixel", 1.0, &["pixel", "pixels"]),
    u("rem", "rem (theo cỡ chữ gốc)", 0.0, &[]),
    u("em", "em (theo cỡ chữ gốc)", 0.0, &[]),
    u("%", "% (của cỡ chữ gốc)", 0.0, &["percent"]),
    u("vw", "vw (1% chiều rộng khung nhìn)", 0.0, &[]),
    u("vh", "vh (1% chiều cao khung nhìn)", 0.0, &[]),
    u("pt", "Point", 4.0 / 3.0, &["point", "points"]),
    u("pc", "Pica", 16.0, &["pica"]),
    u("in", "Inch", 96.0, &["inch", "inches"]),
    u("cm", "Xentimét", 96.0 / 2.54, &[]),
    u("mm", "Milimét", 96.0 / 25.4, &[]),
];

// Base: degree.
static ANGLE: [Unit; 6] = [
    u("deg", "Độ", 1.0, &["°", "degree", "degrees", "độ"]),
    u("rad", "Radian", 180.0 / std::f64::consts::PI, &["radian", "radians"]),
    u("grad", "Gradian", 0.9, &["gon", "gradian", "gradians"]),
    u("turn", "Vòng tròn", 360.0, &["turns", "rev", "revolution", "vòng"]),
    u("arcmin", "Phút cung", 1.0 / 60.0, &["′"]),
    u("arcsec", "Giây cung", 1.0 / 3600.0, &["″"]),
];

// Base: pascal.
static PRESSURE: [Unit; 11] = [
    u("Pa", "Pascal", 1.0, &["pascal"]),
    u("hPa", "Hectopascal", 100.0, &[]),
    u("kPa", "Kilopascal", 1e3, &[]),
    u("MPa", "Megapascal", 1e6, &[]),
    u("bar", "Bar", 1e5, &[]),
    u("mbar", "Milibar", 100.0, &["millibar"]),
    u("atm", "Atmosphere", 101_325.0, &["atmosphere"]),
    u("psi", "Psi", 6_894.757_293_168_361, &["PSI"]),
    u("mmHg", "Milimét thuỷ ngân", 133.322_387_415, &[]),
    // 1/760 atm: 0.14 millionths less than the mmHg it used to stand for.
    u("Torr", "Torr", 101_325.0 / 760.0, &["torr"]),
    u("inHg", "Inch thuỷ ngân", 25.4 * 133.322_387_415, &[]),
];

// Base: joule.
static ENERGY: [Unit; 10] = [
    u("J", "Joule", 1.0, &["joule", "joules"]),
    u("kJ", "Kilojoule", 1e3, &[]),
    u("MJ", "Megajoule", 1e6, &[]),
    u("cal", "Calo", 4.184, &["calorie", "calories"]),
    u("kcal", "Kilocalo", 4184.0, &["Cal", "kilocalorie", "kilocalories"]),
    u("Wh", "Oát giờ", 3600.0, &[]),
    u("kWh", "Kilôoát giờ", 3.6e6, &["số điện"]),
    u("eV", "Electronvolt", 1.602_176_634e-19, &[]),
    u("BTU", "BTU", 1055.055_852_62, &["btu", "Btu"]),
    u("ft·lbf", "Foot-pound", 1.355_817_948_331_400_4, &["ft-lbf", "ftlbf", "ft lbf"]),
];

// Base: watt. hp is the mechanical horsepower, PS (CV in Vietnam) the metric one.
static POWER: [Unit; 9] = [
    u("mW", "Milioát", 1e-3, &["milliwatt", "milliwatts"]),
    u("W", "Oát", 1.0, &["watt", "watts", "oát"]),
    u("kW", "Kilôoát", 1e3, &["kilowatt", "kilowatts"]),
    u("MW", "Megaoát", 1e6, &["megawatt", "megawatts"]),
    u("hp", "Mã lực (hp)", 745.699_871_582_270_2, &["HP", "horsepower", "bhp"]),
    u("PS", "Mã lực mét (PS, CV)", 735.498_75, &["CV", "cv", "metric horsepower", "mã lực"]),
    u("BTU/h", "BTU/giờ", 1055.055_852_62 / 3600.0, &["BTU/hr", "btu/h", "BTUh"]),
    u("kcal/h", "Kilocalo/giờ", 4184.0 / 3600.0, &["kcal/hr"]),
    u("ft·lbf/s", "Foot-pound/giây", 1.355_817_948_331_400_4, &["ft-lbf/s", "ftlbf/s"]),
];

// Base: hertz.
static FREQ: [Unit; 6] = [
    u("Hz", "Hertz", 1.0, &["hz", "hertz"]),
    u("kHz", "Kilohertz", 1e3, &["khz"]),
    u("MHz", "Megahertz", 1e6, &["mhz"]),
    u("GHz", "Gigahertz", 1e9, &["ghz"]),
    u("THz", "Terahertz", 1e12, &["thz"]),
    u("rpm", "Vòng/phút", 1.0 / 60.0, &["RPM", "r/min"]),
];

impl Cat {
    pub fn units(self) -> &'static [Unit] {
        match self {
            Cat::Data => &DATA,
            Cat::Rate => &RATE,
            Cat::Time => &TIME,
            Cat::Length => &LENGTH,
            Cat::Mass => &MASS,
            Cat::Temp => &TEMP,
            Cat::Area => &AREA,
            Cat::Volume => &VOLUME,
            Cat::Speed => &SPEED,
            Cat::Css => &CSS,
            Cat::Angle => &ANGLE,
            Cat::Pressure => &PRESSURE,
            Cat::Energy => &ENERGY,
            Cat::Power => &POWER,
            Cat::Freq => &FREQ,
        }
    }

    /// The key saved in native-tb-units.json.
    pub fn key(self) -> &'static str {
        match self {
            Cat::Data => "data",
            Cat::Rate => "rate",
            Cat::Time => "time",
            Cat::Length => "length",
            Cat::Mass => "mass",
            Cat::Temp => "temp",
            Cat::Area => "area",
            Cat::Volume => "volume",
            Cat::Speed => "speed",
            Cat::Css => "css",
            Cat::Angle => "angle",
            Cat::Pressure => "pressure",
            Cat::Energy => "energy",
            Cat::Power => "power",
            Cat::Freq => "freq",
        }
    }

    pub fn from_key(k: &str) -> Option<Cat> {
        CATS.iter().copied().find(|c| c.key() == k)
    }

    /// The Vietnamese name (pass through `t`).
    pub fn name(self) -> &'static str {
        match self {
            Cat::Data => "Dung lượng dữ liệu",
            Cat::Rate => "Tốc độ truyền",
            Cat::Time => "Thời gian",
            Cat::Length => "Chiều dài",
            Cat::Mass => "Khối lượng",
            Cat::Temp => "Nhiệt độ",
            Cat::Area => "Diện tích",
            Cat::Volume => "Thể tích",
            Cat::Speed => "Vận tốc",
            Cat::Css => "Đơn vị CSS",
            Cat::Angle => "Góc",
            Cat::Pressure => "Áp suất",
            Cat::Energy => "Năng lượng",
            Cat::Power => "Công suất",
            Cat::Freq => "Tần số",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Cat::Data => "database",
            Cat::Rate => "pull",
            Cat::Time => "timer",
            Cat::Length => "sliders",
            Cat::Mass => "hash",
            Cat::Temp => "sun",
            Cat::Area => "table",
            Cat::Volume => "droplet",
            Cat::Speed => "activity",
            Cat::Css => "brackets",
            Cat::Angle => "compare",
            Cat::Pressure => "cloud",
            Cat::Energy => "zap",
            Cat::Power => "power",
            Cat::Freq => "refresh",
        }
    }

    /// A line under the category's title (empty for none).
    fn note(self) -> &'static str {
        match self {
            Cat::Data => "kB, MB, GB… là đơn vị SI (1000); KiB, MiB, GiB… là IEC (1024). 1 byte = 8 bit.",
            Cat::Rate => "Nhà mạng dùng bit/giây (Mbps); trình duyệt và trình tải thường hiện byte/giây (MB/s).",
            Cat::Time => "Tháng và năm lấy trung bình theo lịch Gregory (30,436875 và 365,2425 ngày).",
            Cat::Volume => "Thìa, cốc, pint, quart và gallon theo đơn vị Mỹ (US), trừ gallon Anh.",
            Cat::Css => "rem, em và % tính theo cỡ chữ gốc; vw và vh theo khung nhìn. 1 in = 96 px.",
            Cat::Power => "Mã lực cơ học (hp) = 745,7 W; mã lực mét (PS, CV) = 735,5 W.",
            _ => "",
        }
    }

    /// The unit and value a category starts with.
    fn default_value(self) -> (&'static str, &'static str) {
        match self {
            Cat::Data => ("GiB", "1"),
            Cat::Rate => ("Mbps", "100"),
            Cat::Time => ("h", "1"),
            Cat::Length => ("m", "1"),
            Cat::Mass => ("kg", "1"),
            Cat::Temp => ("°C", "25"),
            Cat::Area => ("m²", "1"),
            Cat::Volume => ("L", "1"),
            Cat::Speed => ("km/h", "100"),
            Cat::Css => ("px", "16"),
            Cat::Angle => ("deg", "90"),
            Cat::Pressure => ("atm", "1"),
            Cat::Energy => ("kWh", "1"),
            Cat::Power => ("kW", "1"),
            Cat::Freq => ("MHz", "1"),
        }
    }

    pub fn index_of(self, sym: &str) -> Option<usize> {
        self.units().iter().position(|u| u.sym == sym)
    }
}

/// The settings the relative CSS units depend on.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CssCtx {
    /// The root (and parent) font size in px, for rem, em and %.
    pub font: f64,
    /// The viewport in px, for vw and vh.
    pub vw: f64,
    pub vh: f64,
}

impl Default for CssCtx {
    fn default() -> Self {
        CssCtx { font: 16.0, vw: 1920.0, vh: 1080.0 }
    }
}

/// How many base units one `unit` of `cat` is (not for temperature).
fn factor(cat: Cat, unit: usize, css: &CssCtx) -> f64 {
    let un = &cat.units()[unit];
    if cat == Cat::Css {
        match un.sym {
            "rem" | "em" => return css.font,
            "%" => return css.font / 100.0,
            "vw" => return css.vw / 100.0,
            "vh" => return css.vh / 100.0,
            _ => {}
        }
    }
    un.factor
}

/// `v` of `unit` in the category's base unit (kelvin for temperature). In decimal where the numbers
/// are short: 273.16 K is 0.01 °C, not 0.010000000000048.
pub fn to_base(cat: Cat, unit: usize, v: f64, css: &CssCtx) -> f64 {
    if cat == Cat::Temp {
        return match TEMP[unit].sym {
            "°C" => arith("+", v, 273.15),
            // Through °R, exact for a short decimal; the division by 9 comes last.
            "°F" => arith("/", arith("*", arith("+", v, 459.67), 5.0), 9.0),
            "°R" => arith("/", arith("*", v, 5.0), 9.0),
            _ => v,
        };
    }
    arith("*", v, factor(cat, unit, css))
}

/// The base value `b` in `unit`.
pub fn from_base(cat: Cat, unit: usize, b: f64, css: &CssCtx) -> f64 {
    if cat == Cat::Temp {
        return match TEMP[unit].sym {
            "°C" => arith("-", b, 273.15),
            "°F" => arith("-", arith("/", arith("*", b, 9.0), 5.0), 459.67),
            "°R" => arith("/", arith("*", b, 9.0), 5.0),
            _ => b,
        };
    }
    let f = factor(cat, unit, css);
    if f == 0.0 { f64::NAN } else { arith("/", b, f) }
}

/// `v` of unit `from` in unit `to` (same category).
pub fn convert(cat: Cat, from: usize, to: usize, v: f64, css: &CssCtx) -> f64 {
    if from == to {
        return v;
    }
    if cat == Cat::Temp {
        // Between °C and °F directly: kelvin's 273.15 costs digits near zero.
        match (TEMP[from].sym, TEMP[to].sym) {
            ("°C", "°F") => return arith("+", arith("/", arith("*", v, 9.0), 5.0), 32.0),
            ("°F", "°C") => return arith("/", arith("*", arith("-", v, 32.0), 5.0), 9.0),
            _ => {}
        }
    }
    from_base(cat, to, to_base(cat, from, v, css), css)
}

// ---- numbers ----

/// Reads a number as people type it: "1234.5", "1,234.5", "1 234,5", "1.234,5", "-2e-3", "1_000".
/// A lone comma is a decimal comma unless it can group thousands: one to three digits, not
/// starting with 0, before it and exactly three after ("1,234", but "0,125" is an eighth).
pub fn parse_number(s: &str) -> Option<f64> {
    let s: String = s.trim().chars().filter(|c| !matches!(c, '_' | ' ' | '\u{a0}' | '\u{202f}' | '\u{2009}' | '\'')).collect();
    if s.is_empty() {
        return None;
    }
    let s = s.replace('−', "-");
    // Several separators can only group thousands: "1,2,3" is not 123.
    let grouped = |s: &str, sep: char| {
        let int = s.trim_start_matches(['-', '+']);
        let parts: Vec<&str> = int.split(sep).collect();
        let last = parts.len() - 1;
        parts.iter().enumerate().all(|(i, g)| if i == 0 { (1..=3).contains(&g.len()) } else if i == last { g.len() == 3 } else { matches!(g.len(), 2 | 3) })
    };
    let commas = s.matches(',').count();
    let dots = s.matches('.').count();
    let norm = if commas > 0 && dots > 0 {
        // The one that comes last is the decimal mark.
        let (group, mark) = if s.rfind(',') > s.rfind('.') { ('.', ',') } else { (',', '.') };
        let (int, frac) = s.rsplit_once(mark)?;
        if !grouped(int, group) {
            return None;
        }
        format!("{}.{frac}", int.replace(group, ""))
    } else if commas == 1 {
        let (head, after) = s.split_once(',').unwrap_or((&s, ""));
        let head = head.trim_start_matches(['-', '+']);
        // "0,125" and "12345,678" cannot be grouped thousands: the comma is the decimal mark.
        let thousands = after.len() == 3 && after.chars().all(|c| c.is_ascii_digit()) && (1..=3).contains(&head.len()) && !head.starts_with('0');
        if thousands { s.replace(',', "") } else { s.replace(',', ".") }
    } else if commas > 1 || dots > 1 {
        let sep = if commas > 1 { ',' } else { '.' };
        if !grouped(&s, sep) {
            return None;
        }
        s.replace(sep, "")
    } else {
        s
    };
    // Only plain decimal notation (no "inf", "nan", hex…).
    if !norm.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')) {
        return None;
    }
    norm.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// A value field: a number as people type it (`parse_number`), or else an arithmetic expression
/// the calculator reads ("1920 / 3", "2 ** 10", "(5 + 3) * 1.5"). None when neither works or the
/// result is not finite.
pub fn read_value(s: &str) -> Option<f64> {
    if let Some(v) = parse_number(s) {
        return Some(v);
    }
    // Only something that looks like arithmetic: a bare word is not tried.
    if !s.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    crate::tb_calc::engine::eval(s, None).ok().map(|v| v.as_f64()).filter(|v| v.is_finite())
}

/// How the integer part of a number is grouped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Comma,
    Space,
    None,
}

impl Group {
    fn key(self) -> &'static str {
        match self {
            Group::Comma => "comma",
            Group::Space => "space",
            Group::None => "none",
        }
    }

    fn from_key(k: &str) -> Group {
        match k {
            "space" => Group::Space,
            "none" => Group::None,
            _ => Group::Comma,
        }
    }

    fn sep(self) -> &'static str {
        match self {
            Group::Comma => ",",
            Group::Space => "\u{202f}",
            Group::None => "",
        }
    }
}

fn trim_zeros(s: &str) -> &str {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }
}

/// Whole digits (and a minus) grouped by thousands.
fn group_int(s: &str, group: Group) -> String {
    let (sign, int) = s.strip_prefix('-').map_or(("", s), |r| ("-", r));
    let mut out = String::from(sign);
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push_str(group.sep());
        }
        out.push(c);
    }
    out
}

/// Scientific notation with up to `sig` significant digits: "1.602177e-19".
fn sci(x: f64, sig: usize) -> String {
    let s = format!("{:.*e}", sig.saturating_sub(1), x);
    match s.split_once('e') {
        Some((m, e)) => format!("{}e{}", trim_zeros(m), e),
        None => s,
    }
}

/// Formats `x` for people: at most `dp` decimals (more for small numbers, so they keep 4
/// significant digits), no float noise, trailing zeros dropped, the integer part grouped with
/// `group`; scientific notation when it is very large or very small.
pub fn fmt_num(x: f64, dp: usize, group: Group) -> String {
    if !x.is_finite() {
        return "—".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    let a = x.abs();
    // Whole numbers held exactly keep all their digits: 1 PiB and 1 EiB in bytes. Past 2^53 only
    // the ones with few significant bits, the rest are rounded results.
    let whole = x.fract() == 0.0 && (a <= WHOLE_EXACT || (a < 1e21 && (a as u128) >> (a as u128).trailing_zeros() < 1 << 32));
    if whole {
        return group_int(&format!("{}", x as i128), group);
    }
    if !(1e-6..1e15).contains(&a) {
        return sci(x, (dp + 1).clamp(4, 12));
    }
    let lead = a.log10().floor() as i32;
    let dec = if lead < 0 { (dp as i32).max(-lead + 3) } else { dp as i32 }.clamp(0, 15) as usize;
    // Rounded half away from zero on 15 significant digits: no binary noise like
    // 0.30000000000000004, and 2.5 with no decimals is 3 (plain `{:.0}` gives 2).
    let s = crate::tb_calc::engine::fixed_dp(x, dec);
    let s = trim_zeros(&s);
    let (sign, s) = match s.strip_prefix('-') {
        Some(r) => ("-", r),
        None => ("", s),
    };
    if s == "0" {
        return "0".into();
    }
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    let mut out = format!("{sign}{}", group_int(int, group));
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

/// A value put back into a field: the shown rounding when that reads back as the same number,
/// else 15 significant digits, so "5 ft 11 in" opens as 5.91666666666667 ft (not 5.916667, which
/// gives 180.340010 cm) and swapping a pin back and forth does not drift by the display rounding.
pub fn value_text(x: f64, dp: usize) -> String {
    let short = fmt_num(x, dp, Group::None);
    if parse_number(&short) == Some(x) { short } else { crate::tb_calc::engine::fmt_float(x) }
}

/// The quick box text for the opposite conversion: "180.34 cm in ft" for "5 ft 11 in to cm".
pub fn swapped_query(cat: Cat, from: usize, to: usize, result: f64, dp: usize) -> String {
    format!("{} {} in {}", value_text(result, dp), cat.units()[to].sym, cat.units()[from].sym)
}

/// A duration for people: "850 ms", "42.5 s", "6 min 40 s", "1 d 2 h 3 min" (the three largest
/// parts).
pub fn fmt_duration(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "—".into();
    }
    // The cut-offs sit where the 2-decimal text would round up to the next unit ("1,000 ms",
    // "60 s").
    if secs < 0.999_995 {
        return format!("{} ms", fmt_num(secs * 1000.0, 2, Group::Comma));
    }
    if secs < 59.995 {
        return format!("{} s", fmt_num(secs, 2, Group::Comma));
    }
    // Past 30 million years the parts are noise (and then overflow the count).
    if secs >= 1e15 {
        return format!("{} d", fmt_num(secs / 86400.0, 0, Group::Comma));
    }
    let total = secs.round() as u64;
    let parts = [(total / 86400, "d"), (total % 86400 / 3600, "h"), (total % 3600 / 60, "min"), (total % 60, "s")];
    let first = parts.iter().position(|p| p.0 > 0).unwrap_or(3);
    parts[first..(first + 3).min(4)]
        .iter()
        .filter(|p| p.0 > 0)
        .map(|(n, u)| format!("{} {u}", fmt_num(*n as f64, 0, Group::Comma)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The category `delta` places after `c` in the list, wrapping around at both ends.
pub fn step_cat(c: Cat, delta: i32) -> Cat {
    let n = CATS.len() as i32;
    let i = CATS.iter().position(|&x| x == c).unwrap_or(0) as i32;
    CATS[(i + delta).rem_euclid(n) as usize]
}

/// True for a temperature colder than absolute zero (0 K), which cannot exist.
pub fn below_absolute_zero(cat: Cat, unit: usize, v: f64, css: &CssCtx) -> bool {
    // A little slack, so -273.15 °C typed exactly is not flagged by rounding.
    cat == Cat::Temp && to_base(cat, unit, v, css) < -1e-9
}

/// True when a quick-box temperature (typed or converted) is colder than absolute zero.
pub fn quick_below_zero(q: &Quick, css: &CssCtx) -> bool {
    match *q {
        Quick::Convert { cat, from, value, .. } => below_absolute_zero(cat, from, value, css),
        Quick::Show { cat, unit, value } => below_absolute_zero(cat, unit, value, css),
        Quick::Download { .. } => false,
    }
}

/// How long `bytes` take at `bps` bits per second.
pub fn download_secs(bytes: f64, bps: f64) -> f64 {
    if bps <= 0.0 { f64::INFINITY } else { bytes * 8.0 / bps }
}

// ---- the quick box ----

/// Every unit a name can mean, best first: symbols, then other spellings, then the same ignoring
/// case (and a trailing plural "s"); within each, in category order.
pub fn lookup(name: &str) -> Vec<(Cat, usize)> {
    let n = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let n = n.trim_end_matches('.');
    if n.is_empty() {
        return Vec::new();
    }
    fn add(out: &mut Vec<(Cat, usize)>, pred: impl Fn(&Unit) -> bool) {
        for c in CATS {
            for (i, un) in c.units().iter().enumerate() {
                if pred(un) && !out.contains(&(c, i)) {
                    out.push((c, i));
                }
            }
        }
    }
    let mut out: Vec<(Cat, usize)> = Vec::new();
    add(&mut out, |un| un.sym == n);
    add(&mut out, |un| un.aliases.contains(&n));
    let lower = n.to_lowercase();
    let same = |un: &Unit, l: &str| un.sym.to_lowercase() == l || un.aliases.iter().any(|a| a.to_lowercase() == l);
    add(&mut out, |un| same(un, &lower));
    if out.is_empty() && lower.len() > 2 && lower.ends_with('s') {
        let one = &lower[..lower.len() - 1];
        add(&mut out, |un| same(un, one));
    }
    out
}

/// The byte length of a space that groups thousands at the start of `s`: one followed by exactly
/// three digits.
fn thousands_space(s: &str) -> Option<usize> {
    let c = s.chars().next().filter(|c| matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\u{2009}'))?;
    let rest = s[c.len_utf8()..].as_bytes();
    (rest.iter().take_while(|b| b.is_ascii_digit()).count() == 3).then_some(c.len_utf8())
}

/// Splits "1.5h" or "5 GiB" into the number and the rest.
fn split_quantity(s: &str) -> Option<(f64, &str)> {
    let s = s.trim();
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    if s.starts_with('−') {
        i = '−'.len_utf8();
    }
    let mut digits = false;
    // The digits since the last separator, 9 once a decimal mark may have been passed.
    let mut run = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_digit() {
            digits = true;
            run += 1;
            i += 1;
        } else if let Some(n) = thousands_space(&s[i..]).filter(|_| (1..=3).contains(&run)) {
            // "1 234 567 MB", also with the narrow space the app groups with.
            i += n;
            run = 0;
        } else if matches!(c, b'.' | b',' | b'_') && i + 1 < b.len() && b[i + 1].is_ascii_digit() {
            run = 9;
            i += 1;
        } else if (c == b'e' || c == b'E') && digits {
            // An exponent only when digits follow ("5e3"), not "5 eV".
            let mut j = i + 1;
            if j < b.len() && (b[j] == b'-' || b[j] == b'+') {
                j += 1;
            }
            if j < b.len() && b[j].is_ascii_digit() {
                run = 9;
                i = j;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    if !digits {
        return None;
    }
    let v = parse_number(&s[..i])?;
    Some((v, s[i..].trim()))
}

/// "5 ft 11 in", "1 h 30 min", "2 lb 3 oz": several quantities of one kind side by side, added
/// up. Returns the category, the first quantity's unit and the total in that unit; None for a
/// single quantity or when the units do not share a category (temperatures do not add up). A
/// leading minus covers the whole: "-1 h 30 min" is −90 min.
pub fn compound_quantity(s: &str, css: &CssCtx) -> Option<(Cat, usize, f64)> {
    let mut parts: Vec<(f64, &str)> = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() {
        let (v, after) = split_quantity(rest)?;
        // The unit runs up to the next number: a space followed by a digit (so "fl oz" and
        // "m2" stay whole).
        let b = after.as_bytes();
        let end = (1..b.len()).find(|&k| b[k - 1].is_ascii_whitespace() && (b[k].is_ascii_digit() || (b[k] == b'.' && b.get(k + 1).is_some_and(u8::is_ascii_digit)))).unwrap_or(b.len());
        let name = after[..end].trim();
        if name.is_empty() {
            return None;
        }
        parts.push((v, name));
        rest = after[end..].trim();
        if parts.len() > 8 {
            return None;
        }
    }
    if parts.len() < 2 {
        return None;
    }
    let sign = if parts[0].0 < 0.0 { -1.0 } else { 1.0 };
    for (cat, _) in lookup(parts[0].1) {
        if cat == Cat::Temp {
            continue;
        }
        let units: Option<Vec<usize>> = parts.iter().map(|(_, n)| lookup(n).into_iter().find(|c| c.0 == cat).map(|c| c.1)).collect();
        let Some(units) = units else { continue };
        let base: f64 = parts.iter().zip(&units).enumerate().map(|(k, ((v, _), &un))| to_base(cat, un, if k == 0 { *v } else { sign * v.abs() }, css)).sum();
        let total = from_base(cat, units[0], base, css);
        return total.is_finite().then_some((cat, units[0], total));
    }
    None
}

#[derive(Clone, Debug, PartialEq)]
pub enum Quick {
    /// "5 GiB in MB".
    Convert { cat: Cat, from: usize, to: usize, value: f64, result: f64 },
    /// "5 GiB": just a quantity.
    Show { cat: Cat, unit: usize, value: f64 },
    /// "5 GB at 100 Mbps".
    Download { size: f64, size_unit: usize, rate: f64, rate_unit: usize, secs: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub enum QErr {
    NoNumber,
    NoUnit,
    Unknown(String),
    Mismatch(String, String),
    /// The result does not fit a float ("1e300 PB in bit").
    TooLarge,
}

impl QErr {
    fn text(&self) -> String {
        match self {
            QErr::NoNumber => t("Bắt đầu bằng một số, ví dụ 5 GiB in MB").into(),
            QErr::NoUnit => t("Thiếu đơn vị sau số").into(),
            QErr::Unknown(u) => tf(format!("Không biết đơn vị “{u}”")),
            QErr::Mismatch(a, b) => tf(format!("Không đổi được {a} sang {b}: khác loại đại lượng")),
            QErr::TooLarge => t("Kết quả quá lớn để tính").into(),
        }
    }
}

/// Finds the separators in `s` ("in", "to", "->"…), rightmost first, as (start, end) byte ranges.
fn separators(s: &str, words: &[&str], symbols: &[&str]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for w in words {
        let pat = format!(" {w} ");
        // Matched on `s` itself, char by char, so every offset is a char boundary of `s`
        // (lowercasing a copy changes byte lengths: "İ" grows, the Kelvin sign shrinks).
        for (at, _) in s.char_indices() {
            if let Some(len) = starts_with_ci(&s[at..], &pat) {
                out.push((at, at + len));
            }
        }
    }
    for sym in symbols {
        let mut from = 0;
        while let Some(i) = s[from..].find(sym) {
            let at = from + i;
            out.push((at, at + sym.len()));
            from = at + sym.len();
        }
    }
    out.sort_by(|a, b| b.0.cmp(&a.0));
    out
}

/// If `hay` starts with `pat` (lowercase), ignoring case, the byte length of that prefix of `hay`.
fn starts_with_ci(hay: &str, pat: &str) -> Option<usize> {
    let mut hs = hay.char_indices();
    for pc in pat.chars() {
        let (_, hc) = hs.next()?;
        if hc != pc && !hc.to_lowercase().eq(pc.to_lowercase()) {
            return None;
        }
    }
    Some(hs.next().map_or(hay.len(), |(i, _)| i))
}

const CONVERT_WORDS: [&str; 7] = ["in", "to", "into", "as", "sang", "ra", "thành"];
const CONVERT_SYMBOLS: [&str; 4] = ["->", "→", "=>", "="];
const AT_WORDS: [&str; 4] = ["at", "over", "với", "ở"];
const AT_SYMBOLS: [&str; 1] = ["@"];

/// Reads the quick box: "5 GiB in MB", "72 F to C", "1.5h in min", "5 GB at 100 Mbps", "5 GiB".
/// None for an empty box.
pub fn quick(input: &str, css: &CssCtx) -> Option<Result<Quick, QErr>> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    // Pad so " in " also matches right after the unit and before the target.
    let padded = format!(" {s} ");
    let mut first_err: Option<QErr> = None;

    // A download time: <size> at <rate>.
    for (a, b) in separators(&padded, &AT_WORDS, &AT_SYMBOLS) {
        let (left, right) = (&padded[..a], &padded[b..]);
        let (Some((size, su)), Some((rate, ru))) = (split_quantity(left), split_quantity(right)) else { continue };
        let size_unit = lookup(su).into_iter().find(|c| c.0 == Cat::Data);
        let rate_unit = lookup(ru).into_iter().find(|c| c.0 == Cat::Rate);
        if let (Some((_, si)), Some((_, ri))) = (size_unit, rate_unit) {
            let secs = download_secs(to_base(Cat::Data, si, size, css), to_base(Cat::Rate, ri, rate, css));
            return Some(Ok(Quick::Download { size, size_unit: si, rate, rate_unit: ri, secs }));
        }
    }

    // A conversion: <value><unit> in <unit>.
    for (a, b) in separators(&padded, &CONVERT_WORDS, &CONVERT_SYMBOLS) {
        let (left, right) = (padded[..a].trim(), padded[b..].trim());
        if let Some((cat, from, value)) = compound_quantity(left, css) {
            let tos = lookup(right);
            match tos.iter().find(|t| t.0 == cat) {
                Some(&(_, to)) => return Some(converted(cat, from, to, value, css)),
                None if tos.is_empty() => first_err.get_or_insert(QErr::Unknown(right.to_string())),
                None => first_err.get_or_insert(QErr::Mismatch(left.to_string(), right.to_string())),
            };
            continue;
        }
        let Some((value, from_name)) = split_quantity(left) else {
            first_err.get_or_insert(QErr::NoNumber);
            continue;
        };
        if from_name.is_empty() {
            first_err.get_or_insert(QErr::NoUnit);
            continue;
        }
        let froms = lookup(from_name);
        let tos = lookup(right);
        if froms.is_empty() {
            first_err.get_or_insert(QErr::Unknown(from_name.to_string()));
            continue;
        }
        if tos.is_empty() {
            first_err.get_or_insert(QErr::Unknown(right.to_string()));
            continue;
        }
        let pair = froms.iter().find_map(|f| tos.iter().find(|t| t.0 == f.0).map(|t| (f.0, f.1, t.1)));
        match pair {
            Some((cat, from, to)) => return Some(converted(cat, from, to, value, css)),
            None => {
                first_err.get_or_insert(QErr::Mismatch(from_name.to_string(), right.to_string()));
            }
        }
    }

    // Just a quantity ("5 GiB"), or several of one kind ("5 ft 11 in").
    if let Some((cat, unit, value)) = compound_quantity(s, css) {
        return Some(Ok(Quick::Show { cat, unit, value }));
    }
    match split_quantity(s) {
        Some((value, name)) if !name.is_empty() => match lookup(name).first() {
            Some(&(cat, unit)) => Some(Ok(Quick::Show { cat, unit, value })),
            None => Some(Err(first_err.unwrap_or(QErr::Unknown(name.to_string())))),
        },
        Some(_) => Some(Err(first_err.unwrap_or(QErr::NoUnit))),
        None => Some(Err(first_err.unwrap_or(QErr::NoNumber))),
    }
}

/// A conversion read from the quick box; an error when the result overflows (it showed "—" and
/// its swap button wrote "inf" into the box).
fn converted(cat: Cat, from: usize, to: usize, value: f64, css: &CssCtx) -> Result<Quick, QErr> {
    let result = convert(cat, from, to, value, css);
    if result.is_finite() { Ok(Quick::Convert { cat, from, to, value, result }) } else { Err(QErr::TooLarge) }
}

/// For "5 GiB" alone: the value in up to three other units where it reads best (1 ≤ |v| < 10 000).
pub fn nice_units(cat: Cat, unit: usize, value: f64, css: &CssCtx) -> Vec<(usize, f64)> {
    let mut v: Vec<(usize, f64)> = (0..cat.units().len())
        .filter(|&i| i != unit)
        .map(|i| (i, convert(cat, unit, i, value, css)))
        .filter(|(_, x)| x.is_finite())
        .collect();
    let nice = |x: f64| (1.0..10_000.0).contains(&x.abs());
    let mut out: Vec<(usize, f64)> = v.iter().copied().filter(|(_, x)| nice(*x)).take(3).collect();
    if out.is_empty() {
        v.truncate(3);
        out = v;
    }
    out
}

/// Every unit of `cat` with the value `value` of `unit` converted into it, in list order (the
/// "all units" table, also what "copy table" writes). Units that cannot hold it are left out.
pub fn all_rows(cat: Cat, unit: usize, value: f64, css: &CssCtx) -> Vec<(usize, f64)> {
    (0..cat.units().len()).map(|i| (i, convert(cat, unit, i, value, css))).filter(|(_, x)| x.is_finite()).collect()
}

/// The "all units" table as tab-separated text: value, symbol, name (one unit per line).
pub fn rows_tsv(cat: Cat, rows: &[(usize, f64)], dp: usize, name: impl Fn(&'static str) -> String) -> String {
    rows.iter().map(|&(i, x)| format!("{}\t{}\t{}", fmt_num(x, dp, Group::None), cat.units()[i].sym, name(cat.units()[i].name))).collect::<Vec<_>>().join("\n")
}

// ---- pinned conversions and the quick-box history ----

/// The most conversions that can be pinned.
pub const MAX_PINS: usize = 12;
/// How many quick-box entries the history keeps.
pub const MAX_HISTORY: usize = 10;

/// A pinned conversion: always shown at the top, with its own value.
#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub cat: Cat,
    pub from: usize,
    pub to: usize,
    pub text: String,
}

impl Pin {
    /// The value converted, or None when the text is not a number.
    pub fn result(&self, css: &CssCtx) -> Option<f64> {
        read_value(&self.text).map(|v| convert(self.cat, self.from, self.to, v, css)).filter(|x| x.is_finite())
    }

    fn same(&self, o: &Pin) -> bool {
        self.cat == o.cat && self.from == o.from && self.to == o.to
    }
}

/// Pins `pin` first unless the same conversion is already pinned (or it converts a unit into
/// itself); at most `MAX_PINS` are kept. True when it was added.
pub fn add_pin(pins: &mut Vec<Pin>, pin: Pin) -> bool {
    if pin.from == pin.to || pins.iter().any(|p| p.same(&pin)) {
        return false;
    }
    pins.insert(0, pin);
    pins.truncate(MAX_PINS);
    true
}

/// Puts `entry` first in the quick-box history (no repeats, at most `MAX_HISTORY`).
pub fn push_history(list: &mut Vec<String>, entry: &str) {
    let e = entry.trim();
    if e.is_empty() {
        return;
    }
    list.retain(|x| x != e);
    list.insert(0, e.to_string());
    list.truncate(MAX_HISTORY);
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct SavedPin {
    cat: String,
    from: String,
    to: String,
    #[serde(default)]
    value: String,
}

fn pin_to_saved(p: &Pin) -> SavedPin {
    SavedPin { cat: p.cat.key().into(), from: p.cat.units()[p.from].sym.into(), to: p.cat.units()[p.to].sym.into(), value: p.text.clone() }
}

/// None when the category or a unit no longer exists.
fn pin_from_saved(s: &SavedPin) -> Option<Pin> {
    let cat = Cat::from_key(&s.cat)?;
    Some(Pin { cat, from: cat.index_of(&s.from)?, to: cat.index_of(&s.to)?, text: s.value.clone() })
}

// ==== persistence (native-tb-units.json) ====

#[derive(Serialize, Deserialize, Default, Clone)]
struct SavedValue {
    unit: String,
    value: String,
}

#[derive(Serialize, Deserialize, Clone)]
struct Saved {
    #[serde(default)]
    category: String,
    #[serde(default)]
    values: BTreeMap<String, SavedValue>,
    #[serde(default = "default_dp")]
    precision: usize,
    #[serde(default)]
    grouping: String,
    #[serde(default)]
    css: CssCtx,
    #[serde(default)]
    download: Option<SavedDownload>,
    #[serde(default)]
    pins: Vec<SavedPin>,
    #[serde(default)]
    history: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone)]
struct SavedDownload {
    size: String,
    size_unit: String,
    rate: String,
    rate_unit: String,
}

fn default_dp() -> usize {
    6
}

impl Default for Saved {
    fn default() -> Self {
        Saved { category: String::new(), values: BTreeMap::new(), precision: default_dp(), grouping: String::new(), css: CssCtx::default(), download: None, pins: Vec::new(), history: Vec::new() }
    }
}

fn shot_mode() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

fn saved_path() -> PathBuf {
    devsuite_server::default_data_dir().join("native-tb-units.json")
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

fn load_saved() -> Saved {
    // A screenshot run shows the defaults, whatever the user last typed (or its own data folder).
    if crate::tb_calc::shot_defaults() {
        return Saved::default();
    }
    load_kept(&saved_path(), &KEEP_SAVED)
}

/// Set while the settings file could not be read or parsed: it is not written in this run.
static KEEP_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Saves `s`: on a worker thread, or on this one when `wait` (the page is closing, so the
/// write must land before the app exits).
fn store_saved(s: &Saved, wait: bool) {
    // A screenshot run never writes the user's settings, nor is a broken file written over.
    if shot_mode() || KEEP_SAVED.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(text) = serde_json::to_string_pretty(s) {
        let seq = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        let path = saved_path();
        if wait {
            write_if_newest(&path, seq, &text);
        } else {
            std::thread::spawn(move || write_if_newest(&path, seq, &text));
        }
    }
}

/// Every save takes a number; a write overtaken by a newer one is dropped, so an older save
/// never lands after a newer one. Each write goes through a temp file and a rename.
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
static SAVE_LOCK: Mutex<u64> = Mutex::new(0);

fn write_if_newest(path: &std::path::Path, seq: u64, text: &str) -> bool {
    let mut last = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if seq <= *last {
        return false;
    }
    *last = seq;
    crate::theme::write_atomic(path, text).is_ok()
}

// ==== UI ====

/// The value a category's table is built from: which row was typed in, and its text.
#[derive(Clone)]
struct Source {
    unit: usize,
    text: String,
}

pub struct State {
    cat: Cat,
    src: HashMap<Cat, Source>,
    dp: usize,
    group: Group,
    css: CssCtx,
    quick: String,
    dl_size: String,
    dl_size_unit: usize,
    dl_rate: String,
    dl_rate_unit: usize,
    /// When something worth saving last changed (saved ~0.8 s later).
    dirty: Option<Instant>,
    /// Focus this row's field next frame (after "open in table").
    focus_row: Option<usize>,
    /// Pinned conversions, newest first.
    pins: Vec<Pin>,
    /// Quick-box entries used before, newest first.
    history: Vec<String>,
    /// Focus the quick box next frame (Ctrl+K).
    focus_quick: bool,
}

impl Default for State {
    fn default() -> Self {
        let saved = load_saved();
        let mut src = HashMap::new();
        for c in CATS {
            let (sym, val) = c.default_value();
            let mut s = Source { unit: c.index_of(sym).unwrap_or(0), text: val.to_string() };
            if let Some(v) = saved.values.get(c.key()) {
                if let Some(i) = c.index_of(&v.unit) {
                    s = Source { unit: i, text: v.value.clone() };
                }
            }
            src.insert(c, s);
        }
        let dl = saved.download.clone();
        let (dl_size, dl_size_unit, dl_rate, dl_rate_unit) = match dl {
            Some(d) => (d.size, Cat::Data.index_of(&d.size_unit).unwrap_or(3), d.rate, Cat::Rate.index_of(&d.rate_unit).unwrap_or(2)),
            None => ("4".to_string(), Cat::Data.index_of("GB").unwrap_or(3), "100".to_string(), Cat::Rate.index_of("Mbps").unwrap_or(2)),
        };
        let mut css = saved.css;
        if !(css.font > 0.0 && css.vw > 0.0 && css.vh > 0.0) {
            css = CssCtx::default();
        }
        State {
            cat: Cat::from_key(&saved.category).unwrap_or(Cat::Data),
            src,
            dp: saved.precision.min(12),
            group: Group::from_key(&saved.grouping),
            css,
            quick: String::new(),
            dl_size,
            dl_size_unit,
            dl_rate,
            dl_rate_unit,
            dirty: None,
            focus_row: None,
            pins: saved.pins.iter().filter_map(pin_from_saved).take(MAX_PINS).collect(),
            history: saved.history.iter().take(MAX_HISTORY).cloned().collect(),
            focus_quick: false,
        }
    }
}

fn copy(ctx: &egui::Context, text: String) {
    ctx.copy_text(text.clone());
    // A long value is cut in the toast (the clipboard has all of it).
    let shown = kit::elide_with(&text, 40.0, |s| s.chars().count() as f32);
    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép {shown}")));
}

#[allow(clippy::too_many_arguments)]
/// A one-line text field, 30 px tall, outlined in red when `bad` and in the accent when `on`.
fn field(ui: &mut egui::Ui, p: &Palette, id: impl std::hash::Hash + std::fmt::Debug, text: &mut String, w: f32, hint: &str, bad: bool, on: bool) -> egui::Response {
    let r = ui.add(
        egui::TextEdit::singleline(text).align(egui::Align2::LEFT_CENTER)
            .id(egui::Id::NULL.with(id))
            .font(egui::TextStyle::Monospace)
            .hint_text(hint)
            .desired_width(w)
            .min_size(vec2(w, 30.0))
            .margin(egui::Margin::symmetric(8, 4)),
    );
    if bad {
        ui.painter().rect_stroke(r.rect, 4.0, Stroke::new(1.5, kit::RED), egui::StrokeKind::Inside);
    } else if on && !r.has_focus() {
        ui.painter().rect_stroke(r.rect, 4.0, Stroke::new(1.0, p.accent.gamma_multiply(0.7)), egui::StrokeKind::Inside);
    }
    r
}

/// A titled card.
fn card(ui: &mut egui::Ui, p: &Palette, title: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).family(crate::theme::semibold()).size(13.0).color(p.fg));
        ui.add_space(8.0);
        add(ui);
    });
    ui.add_space(12.0);
}

/// A unit picker (combo box) for the download card, 30 px tall.
fn unit_combo(ui: &mut egui::Ui, id: &str, cat: Cat, sel: &mut usize) -> bool {
    let before = *sel;
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 30.0;
        egui::ComboBox::from_id_salt(id).selected_text(cat.units()[*sel].sym).width(84.0).show_ui(ui, |ui| {
            for (i, un) in cat.units().iter().enumerate() {
                ui.selectable_value(sel, i, format!("{}  ·  {}", un.sym, t(un.name)));
            }
        });
    });
    *sel != before
}

/// A number setting (CSS base font and viewport), 30 px tall.
fn num_drag(ui: &mut egui::Ui, v: &mut f64, range: std::ops::RangeInclusive<f64>, speed: f64, suffix: &str) -> bool {
    ui.add_sized([86.0, 30.0], egui::DragValue::new(v).range(range).speed(speed).suffix(suffix)).changed()
}

/// The width of the download card beside the table, and the content width from which it goes there.
const DOWNLOAD_W: f32 = 380.0;
const SIDE_BY_SIDE_W: f32 = 1100.0;

impl State {
    fn touch(&mut self) {
        self.dirty = Some(Instant::now());
    }

    fn save_now(&mut self, wait: bool) {
        self.dirty = None;
        let values = CATS
            .iter()
            .filter_map(|c| self.src.get(c).map(|s| (c.key().to_string(), SavedValue { unit: c.units()[s.unit].sym.to_string(), value: s.text.clone() })))
            .collect();
        store_saved(&Saved {
            category: self.cat.key().to_string(),
            values,
            precision: self.dp,
            grouping: self.group.key().to_string(),
            css: self.css,
            download: Some(SavedDownload {
                size: self.dl_size.clone(),
                size_unit: Cat::Data.units()[self.dl_size_unit].sym.to_string(),
                rate: self.dl_rate.clone(),
                rate_unit: Cat::Rate.units()[self.dl_rate_unit].sym.to_string(),
            }),
            pins: self.pins.iter().map(pin_to_saved).collect(),
            history: self.history.clone(),
        }, wait);
    }

    /// Pins a conversion and says so.
    fn pin(&mut self, ctx: &egui::Context, pin: Pin) {
        let (cat, from, to) = (pin.cat, pin.from, pin.to);
        let label = format!("{} → {}", cat.units()[from].sym, cat.units()[to].sym);
        if add_pin(&mut self.pins, pin) {
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã ghim {label}")));
            self.touch();
        } else {
            kit::toast(ctx, kit::Kind::Info, tf(format!("{label} đã được ghim")));
        }
    }

    fn fmt(&self, x: f64) -> String {
        fmt_num(x, self.dp, self.group)
    }

    /// The number as copied: the same rounding, no grouping.
    fn raw(&self, x: f64) -> String {
        fmt_num(x, self.dp, Group::None)
    }

    /// Puts a quick-box result into the table (and the download card).
    fn apply_quick(&mut self, q: &Quick) {
        let entry = self.quick.clone();
        push_history(&mut self.history, &entry);
        match *q {
            Quick::Convert { cat, from, value, to, .. } => {
                self.cat = cat;
                self.src.insert(cat, Source { unit: from, text: value_text(value, self.dp) });
                self.focus_row = Some(to);
            }
            Quick::Show { cat, unit, value } => {
                self.cat = cat;
                self.src.insert(cat, Source { unit, text: value_text(value, self.dp) });
                self.focus_row = Some(unit);
            }
            Quick::Download { size, size_unit, rate, rate_unit, .. } => {
                self.cat = Cat::Rate;
                self.dl_size = value_text(size, self.dp);
                self.dl_size_unit = size_unit;
                self.dl_rate = value_text(rate, self.dp);
                self.dl_rate_unit = rate_unit;
            }
        }
        self.touch();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        show_load_problems(&ctx);
        if let Some(at) = self.dirty {
            if at.elapsed() >= Duration::from_millis(800) {
                self.save_now(false);
            } else {
                ctx.request_repaint_after(Duration::from_millis(850));
            }
        }
        // Alt+↑ / Alt+↓ step through the categories from anywhere on the page.
        let step = ctx.input_mut(|i| {
            if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowDown) {
                1
            } else if i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp) {
                -1
            } else {
                0
            }
        });
        if step != 0 {
            self.cat = step_cat(self.cat, step);
            self.touch();
        }

        self.toolbar(ui, p);
        let w = ui.available_width();
        if w >= 640.0 {
            let list_w = 196.0;
            let h = ui.available_height();
            // 0 between the two panes only: they inherited it, so titles touched their icons and
            // labels their boxes.
            let (sx, sy) = (ui.spacing().item_spacing.x, ui.spacing().item_spacing.y);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.allocate_ui_with_layout(vec2(list_w, h), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_min_size(vec2(list_w, h));
                    // A selected row fills its clip rect, which was the whole page: its band ran
                    // on behind the content pane.
                    let pane = egui::Rect::from_min_size(ui.max_rect().min, vec2(list_w, h));
                    ui.shrink_clip_rect(pane);
                    egui::ScrollArea::vertical().id_salt("tbu-cats").auto_shrink([false, false]).show(ui, |ui| {
                        ui.add_space(6.0);
                        self.cat_list(ui, p);
                    });
                });
                let x = ui.cursor().left();
                // From the toolbar's line, over the spacing between them.
                ui.painter().vline(x, ui.max_rect().top() - sy..=ui.max_rect().top() + h, Stroke::new(1.0, p.border));
                ui.allocate_ui_with_layout(vec2(ui.available_width(), h), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = sx;
                    self.content(ui, p, false);
                });
            });
        } else {
            self.content(ui, p, true);
        }
    }

    fn cat_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        for c in CATS {
            let sel = c == self.cat;
            let r = kit::tree_row(ui, p, c.icon(), t(c.name()), "", sel, sel);
            if r.clicked() && !sel {
                self.cat = c;
                self.touch();
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        let result = quick(&self.quick, &self.css);
        // Ctrl+K jumps to the quick box from anywhere on the page.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)) {
            self.focus_quick = true;
        }
        let bar = kit::toolbar_frame(p).inner_margin(egui::Margin::symmetric(10, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            // The row starts as tall as its boxes, so what comes before the first one centres on it.
            ui.spacing_mut().interact_size.y = 30.0;
            ui.horizontal_wrapped(|ui| {
                crate::icons::show(ui, "search", 15.0, p.fg3);
                let w = (ui.available_width() * 0.45).clamp(200.0, 380.0);
                let bad = matches!(result, Some(Err(_)));
                let r = field(ui, p, "tbu-quick", &mut self.quick, w, t("Đổi nhanh: 5 GiB in MB · 72 F to C · 1.5h in min"), bad, false);
                if std::mem::take(&mut self.focus_quick) {
                    r.request_focus();
                }
                let r = r.on_hover_text(t("Gõ một phép đổi: 5 GiB in MB, 72 F to C, 1.5h in min, 100 km/h to mph, 12pt in px. Nhiều số cùng loại được cộng lại: 5 ft 11 in to cm, 1 h 30 min in min. Thời gian tải: 5 GB at 100 Mbps.\n\nPhím tắt:\nCtrl+K: tới ô đổi nhanh\nEnter: mở trong bảng\nCtrl+Enter: ghim phép đổi\nEsc: xoá ô\nAlt+↑ / Alt+↓: đổi loại đơn vị"));
                // egui drops the focus on Escape before the field runs, so `has_focus` alone
                // never saw it: the box was not cleared.
                if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.quick.clear();
                    self.focus_quick = true;
                }
                // A single-line field keeps the focus on Ctrl+Enter (egui only ends input on a
                // plain Enter), so the pin shortcut is read while it still has the focus.
                let (enter_key, cmd) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.command));
                let pin_key = enter_key && cmd && r.has_focus();
                let enter = enter_key && !cmd && r.lost_focus();
                if enter && !matches!(result, Some(Ok(_))) {
                    // Nothing to open: stay in the box to fix the text.
                    self.focus_quick = true;
                }
                if !self.history.is_empty() {
                    let h = kit::icon_btn(ui, p, "history", t("Phép đổi đã dùng"));
                    let mut pick: Option<String> = None;
                    let mut clear = false;
                    egui::Popup::menu(&h).show(|ui| {
                        ui.set_min_width(220.0);
                        for e in &self.history {
                            if ui.button(RichText::new(e).monospace()).clicked() {
                                pick = Some(e.clone());
                            }
                        }
                        ui.separator();
                        if ui.button(t("Xoá lịch sử")).clicked() {
                            clear = true;
                        }
                    });
                    if let Some(e) = pick {
                        self.quick = e;
                        self.focus_quick = true;
                    }
                    if clear {
                        self.history.clear();
                        self.touch();
                    }
                }
                match &result {
                    Some(Ok(q)) => {
                        let (text, copy_text, copy_unit) = self.quick_text(q);
                        ui.label(RichText::new(&text).monospace().size(13.0).color(p.accent));
                        if quick_below_zero(q, &self.css) {
                            crate::icons::show(ui, "alert", 15.0, kit::RED).on_hover_text(t("Lạnh hơn độ không tuyệt đối (0 K = −273,15 °C = −459,67 °F): nhiệt độ này không tồn tại."));
                        }
                        if kit::icon_btn(ui, p, "copy", t("Sao chép số (Shift: kèm đơn vị)")).clicked() {
                            let entry = self.quick.clone();
                            push_history(&mut self.history, &entry);
                            self.touch();
                            copy(&ctx, if ui.input(|i| i.modifiers.shift) { copy_unit } else { copy_text });
                        }
                        if let Quick::Convert { cat, from, to, value, result } = *q {
                            if kit::icon_btn(ui, p, "swap", t("Đổi chiều: đổi kết quả ngược về đơn vị ban đầu")).clicked() {
                                self.quick = swapped_query(cat, from, to, result, self.dp);
                                self.focus_quick = true;
                            }
                            let pin = kit::icon_btn(ui, p, "pin", t("Ghim phép đổi này lên đầu trang (Ctrl+Enter)"));
                            if pin.clicked() || pin_key {
                                let entry = self.quick.clone();
                                push_history(&mut self.history, &entry);
                                let text = value_text(value, self.dp);
                                self.pin(&ctx, Pin { cat, from, to, text });
                            }
                        }
                        let open = kit::btn(ui, p, "table", t("Mở trong bảng")).on_hover_text(t("Đưa giá trị này vào bảng đổi đơn vị (Enter)"));
                        if open.clicked() || enter {
                            let q = q.clone();
                            self.apply_quick(&q);
                        }
                    }
                    Some(Err(e)) => {
                        crate::icons::show(ui, "alert", 15.0, kit::RED);
                        ui.label(RichText::new(e.text()).size(12.0).color(p.fg2));
                    }
                    None => {}
                }
                let small = || egui::FontId::proportional(12.0);
                let sp = ui.spacing().item_spacing.x;
                let need = 13.0 + sp + text_w(ui, t("Số lẻ"), small()) + sp + seg_w(ui, &["0", "2", "4", "6", "8", "12"]);
                if !keep_together(ui, need) {
                    kit::tb_sep(ui, p);
                }
                ui.label(RichText::new(t("Số lẻ")).size(12.0).color(p.fg2));
                let mut dp = self.dp;
                if kit::seg(ui, p, &mut dp, &[(0, "0"), (2, "2"), (4, "4"), (6, "6"), (8, "8"), (12, "12")]) {
                    self.dp = dp;
                    self.touch();
                }
                let need = text_w(ui, t("Nhóm số"), small()) + sp + seg_w(ui, &["1,234", "1 234", "1234"]);
                if !keep_together(ui, need + 8.0) {
                    ui.add_space(8.0);
                }
                ui.label(RichText::new(t("Nhóm số")).size(12.0).color(p.fg2));
                let mut g = self.group;
                if kit::seg(ui, p, &mut g, &[(Group::Comma, "1,234"), (Group::Space, "1 234"), (Group::None, "1234")]) {
                    self.group = g;
                    self.touch();
                }
            });
        });
        let bar = bar.response.rect;
        ui.painter().hline(bar.x_range(), bar.bottom(), Stroke::new(1.0, p.border));
    }

    /// The quick result as shown, as copied, and as copied with its unit (Shift).
    fn quick_text(&self, q: &Quick) -> (String, String, String) {
        match *q {
            Quick::Convert { cat, from, to, value, result } => {
                let (fu, tu) = (cat.units()[from].sym, cat.units()[to].sym);
                let raw = self.raw(result);
                (format!("{} {fu} = {} {tu}", self.fmt(value), self.fmt(result)), raw.clone(), format!("{raw} {tu}"))
            }
            Quick::Show { cat, unit, value } => {
                let nice = nice_units(cat, unit, value, &self.css);
                let parts: Vec<String> = nice.iter().map(|&(i, x)| format!("{} {}", self.fmt(x), cat.units()[i].sym)).collect();
                let (first, first_unit) = match nice.first() {
                    Some(&(i, x)) => (self.raw(x), format!("{} {}", self.raw(x), cat.units()[i].sym)),
                    None => (String::new(), String::new()),
                };
                (format!("{} {} = {}", self.fmt(value), cat.units()[unit].sym, parts.join(" · ")), first, first_unit)
            }
            Quick::Download { size, size_unit, rate, rate_unit, secs } => {
                let d = fmt_duration(secs);
                (
                    tf(format!("{} {} ở {} {} ≈ {d}", self.fmt(size), DATA[size_unit].sym, self.fmt(rate), RATE[rate_unit].sym)),
                    d.clone(),
                    d,
                )
            }
        }
    }

    fn content(&mut self, ui: &mut egui::Ui, p: &Palette, narrow: bool) {
        egui::ScrollArea::vertical().id_salt("tbu-content").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 14, right: 14, top: 12, bottom: 12 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                // Rows as tall as their 30 px boxes: a label before one sat 2 px above its text.
                ui.spacing_mut().interact_size.y = 30.0;
                if narrow {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(t("Loại")).size(12.0).color(p.fg2));
                        ui.scope(|ui| {
                            ui.spacing_mut().interact_size.y = 30.0;
                            let w = (ui.available_width() - 8.0).clamp(140.0, 260.0);
                            egui::ComboBox::from_id_salt("tbu-cat").selected_text(t(self.cat.name())).width(w).show_ui(ui, |ui| {
                                for c in CATS {
                                    if ui.selectable_label(c == self.cat, t(c.name())).clicked() && c != self.cat {
                                        self.cat = c;
                                        self.touch();
                                    }
                                }
                            });
                        });
                    });
                    ui.add_space(10.0);
                }
                self.pins_ui(ui, p);
                let cat = self.cat;
                ui.horizontal(|ui| {
                    crate::icons::show(ui, cat.icon(), 18.0, p.accent);
                    ui.label(RichText::new(t(cat.name())).family(crate::theme::semibold()).size(16.0).color(p.fg));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Too little room beside the title (narrow layout): icon buttons, so they
                        // do not paint over it.
                        let compact = ui.available_width() < 230.0;
                        let copy_tip = t("Sao chép giá trị ở mọi đơn vị (dạng TSV, dán được vào bảng tính)");
                        let reset_tip = t("Đưa loại này về giá trị mặc định");
                        let src = self.src.get(&cat).cloned();
                        if let Some(v) = src.as_ref().and_then(|s| read_value(&s.text).map(|v| (s.unit, v))) {
                            let r = if compact { kit::icon_btn(ui, p, "copy", copy_tip) } else { kit::btn(ui, p, "copy", t("Sao chép bảng")).on_hover_text(copy_tip) };
                            if r.clicked() {
                                let rows = all_rows(cat, v.0, v.1, &self.css);
                                ui.ctx().copy_text(rows_tsv(cat, &rows, self.dp, |n| t(n).to_string()));
                                kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã sao chép {} dòng", rows.len())));
                            }
                        }
                        let r = if compact { kit::icon_btn(ui, p, "refresh", reset_tip) } else { kit::btn(ui, p, "refresh", t("Đặt lại")).on_hover_text(reset_tip) };
                        if r.clicked() {
                            let (sym, val) = cat.default_value();
                            self.src.insert(cat, Source { unit: cat.index_of(sym).unwrap_or(0), text: val.to_string() });
                            if cat == Cat::Css {
                                self.css = CssCtx::default();
                            }
                            self.touch();
                        }
                    });
                });
                let note = cat.note();
                if !note.is_empty() {
                    ui.add_space(2.0);
                    ui.label(RichText::new(t(note)).size(12.0).color(p.fg2));
                }
                ui.add_space(10.0);
                if cat == Cat::Css {
                    self.css_settings(ui, p);
                }
                let download = matches!(cat, Cat::Rate | Cat::Data);
                let w = ui.available_width();
                if download && w >= SIDE_BY_SIDE_W {
                    // A wide pane: the download card beside the table, whose fields would
                    // otherwise stretch to over 1000 px.
                    let gap = 12.0;
                    let sx = ui.spacing().item_spacing.x;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.allocate_ui_with_layout(vec2(w - DOWNLOAD_W - gap, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.x = sx;
                            ui.set_width(w - DOWNLOAD_W - gap);
                            self.table(ui, p);
                        });
                        ui.allocate_ui_with_layout(vec2(DOWNLOAD_W, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.x = sx;
                            ui.set_width(DOWNLOAD_W);
                            card(ui, p, t("Thời gian tải"), |ui| self.download_card(ui, p));
                        });
                    });
                    return;
                }
                self.table(ui, p);
                if download {
                    ui.add_space(12.0);
                    card(ui, p, t("Thời gian tải"), |ui| self.download_card(ui, p));
                }
            });
        });
    }

    fn css_settings(&mut self, ui: &mut egui::Ui, p: &Palette) {
        card(ui, p, t("Thiết lập CSS"), |ui| {
            ui.horizontal_wrapped(|ui| {
                let mut changed = false;
                ui.label(RichText::new(t("Cỡ chữ gốc")).size(12.0).color(p.fg2));
                changed |= num_drag(ui, &mut self.css.font, 1.0..=400.0, 0.2, " px");
                let sp = ui.spacing().item_spacing.x;
                let need = 10.0 + text_w(ui, t("Khung nhìn"), egui::FontId::proportional(12.0)) + 86.0 * 2.0 + 12.0 + sp * 3.0;
                if !keep_together(ui, need) {
                    ui.add_space(10.0);
                }
                ui.label(RichText::new(t("Khung nhìn")).size(12.0).color(p.fg2));
                changed |= num_drag(ui, &mut self.css.vw, 1.0..=20_000.0, 2.0, " px");
                ui.label(RichText::new("×").color(p.fg3));
                changed |= num_drag(ui, &mut self.css.vh, 1.0..=20_000.0, 2.0, " px");
                let presets = [("1920×1080", 1920.0, 1080.0), ("1440×900", 1440.0, 900.0), ("390×844", 390.0, 844.0)];
                // One group: they wrapped with one button left behind on the first line.
                let need = 6.0 + presets.iter().map(|x| text_w(ui, x.0, egui::FontId::proportional(13.0)) + 26.0 + sp).sum::<f32>();
                if !keep_together(ui, need) {
                    ui.add_space(6.0);
                }
                for (label, w, h) in presets {
                    if kit::btn(ui, p, "", label).on_hover_text(t("Dùng khung nhìn này")).clicked() {
                        self.css.vw = w;
                        self.css.vh = h;
                        changed = true;
                    }
                }
                if changed {
                    self.touch();
                }
            });
        });
    }

    fn table(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let cat = self.cat;
        let units = cat.units();
        let src = self.src.get(&cat).cloned().unwrap_or(Source { unit: 0, text: String::new() });
        let src_value = read_value(&src.text);
        let bad = !src.text.trim().is_empty() && src_value.is_none();
        let focus_row = self.focus_row.take();
        let mut new_src: Option<Source> = None;
        let mut new_pin: Option<Pin> = None;

        egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(egui::Margin::symmetric(12, 6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, un) in units.iter().enumerate() {
                let is_src = i == src.unit;
                let id = ("tbu-row", cat.key(), i);
                let editing = ui.memory(|m| m.has_focus(egui::Id::NULL.with(id)));
                let value = src_value.map(|v| convert(cat, src.unit, i, v, &self.css));
                let mut text = if is_src {
                    src.text.clone()
                } else {
                    match value {
                        // Ungrouped while being edited: "1,234" with a digit typed after it is
                        // "1,2345", which reads as 1.2345.
                        Some(v) if editing => self.raw(v),
                        Some(v) => self.fmt(v),
                        None => String::new(),
                    }
                };
                let row = ui.horizontal(|ui| {
                    let sp = ui.spacing().item_spacing.x;
                    let w = ui.available_width();
                    let name_w = (w * 0.34).clamp(72.0, 220.0);
                    let sym_w = 62.0;
                    let field_w = (w - name_w - sym_w - 48.0 - sp * 4.0).max(60.0);
                    let (nr, _) = ui.allocate_exact_size(vec2(name_w, 30.0), Sense::hover());
                    let name = t(un.name);
                    let shown = kit::elide(ui, name, name_w - 4.0, 13.0);
                    let color = if is_src { p.fg } else { p.fg2 };
                    let font = if is_src { egui::FontId::new(13.0, crate::theme::semibold()) } else { egui::FontId::proportional(13.0) };
                    ui.painter().text(egui::pos2(nr.left(), nr.center().y), egui::Align2::LEFT_CENTER, &shown, font, color);
                    if shown != name {
                        ui.interact(nr, ui.scope_id().with(("tbu-name", i)), Sense::hover()).on_hover_text(name);
                    }
                    let hint = if src_value.is_none() && !bad { "0" } else { "" };
                    let r = field(ui, p, id, &mut text, field_w, hint, is_src && bad, is_src);
                    if focus_row == Some(i) {
                        r.request_focus();
                    }
                    if r.changed() {
                        new_src = Some(Source { unit: i, text: text.clone() });
                    }
                    let (sr, _) = ui.allocate_exact_size(vec2(sym_w, 30.0), Sense::hover());
                    ui.painter().text(egui::pos2(sr.left() + 4.0, sr.center().y), egui::Align2::LEFT_CENTER, un.sym, egui::FontId::monospace(13.0), if is_src { p.accent } else { p.fg3 });
                    if is_src {
                        ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                    } else {
                        let tip = tf(format!("Ghim phép đổi {} → {}", units[src.unit].sym, un.sym));
                        if kit::icon_btn(ui, p, "pin", &tip).clicked() {
                            new_pin = Some(Pin { cat, from: src.unit, to: i, text: src.text.clone() });
                        }
                    }
                    let tip = t("Sao chép số (Shift: kèm đơn vị)");
                    let c = ui.add_enabled(value.is_some(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "copy", tip));
                    if c.clicked() {
                        if let Some(v) = value {
                            let mut s = self.raw(v);
                            if ui.input(|i| i.modifiers.shift) {
                                s = format!("{s} {}", un.sym);
                            }
                            copy(ui.ctx(), s);
                        }
                    }
                });
                if i + 1 < units.len() {
                    let r = row.response.rect;
                    ui.painter().hline(r.x_range(), r.bottom() + ui.spacing().item_spacing.y / 2.0, Stroke::new(1.0, p.border.gamma_multiply(0.5)));
                }
            }
        });
        if bad {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "alert", 14.0, kit::RED);
                ui.label(RichText::new(t("Không đọc được số hay biểu thức. Ví dụ: 1234.5, 1,234.5, 1 234,5, 2e-3, 1920 / 3")).size(12.0).color(p.fg2));
            });
        } else if src_value.is_some_and(|v| below_absolute_zero(cat, src.unit, v, &self.css)) {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                crate::icons::show(ui, "alert", 14.0, kit::RED);
                ui.label(RichText::new(t("Lạnh hơn độ không tuyệt đối (0 K = −273,15 °C = −459,67 °F): nhiệt độ này không tồn tại.")).size(12.0).color(p.fg2));
            });
        }
        if let Some(s) = new_src {
            self.src.insert(cat, s);
            self.touch();
        }
        if let Some(pin) = new_pin {
            let ctx = ui.ctx().clone();
            self.pin(&ctx, pin);
        }
    }

    /// The pinned conversions, each with its own value, above the category.
    fn pins_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.pins.is_empty() {
            return;
        }
        enum Act {
            Swap(usize),
            Open(usize),
            Unpin(usize),
            Up(usize),
        }
        let mut act: Option<Act> = None;
        let mut changed = false;
        let css = self.css;
        let (dp, group) = (self.dp, self.group);
        let title = tf(format!("Đã ghim ({})", self.pins.len()));
        card(ui, p, &title, |ui| {
            let n = self.pins.len();
            // The "=" signs line up where there is room.
            let sym_font = || egui::FontId::monospace(13.0);
            let sym_w = if ui.available_width() >= 520.0 { self.pins.iter().map(|x| text_w(ui, x.cat.units()[x.from].sym, sym_font())).fold(0.0, f32::max).ceil() } else { 0.0 };
            for (k, pin) in self.pins.iter_mut().enumerate() {
                let units = pin.cat.units();
                let res = pin.result(&css);
                let bad = !pin.text.trim().is_empty() && res.is_none();
                let (cat, to_sym) = (pin.cat, units[pin.to].sym);
                // The buttons (and the category name) at the right of the row.
                let mut buttons = |ui: &mut egui::Ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if kit::icon_btn(ui, p, "close", t("Bỏ ghim")).clicked() {
                            act = Some(Act::Unpin(k));
                        }
                        let tip = t("Sao chép số (Shift: kèm đơn vị)");
                        if ui.add_enabled(res.is_some(), |ui: &mut egui::Ui| kit::icon_btn(ui, p, "copy", tip)).clicked() {
                            if let Some(x) = res {
                                let s = fmt_num(x, dp, Group::None);
                                copy(ui.ctx(), if ui.input(|i| i.modifiers.shift) { format!("{s} {to_sym}") } else { s });
                            }
                        }
                        if kit::icon_btn(ui, p, "table", t("Mở trong bảng")).clicked() {
                            act = Some(Act::Open(k));
                        }
                        if kit::icon_btn(ui, p, "swap", t("Đảo chiều")).clicked() {
                            act = Some(Act::Swap(k));
                        }
                        if k > 0 && kit::icon_btn(ui, p, "arrow-up", t("Đưa lên trên")).clicked() {
                            act = Some(Act::Up(k));
                        } else if k == 0 && n > 1 {
                            // The arrow's place, so the category names line up.
                            ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                        }
                        // Only in the room left: in the narrow layout the full name painted over
                        // the result.
                        let name = t(cat.name());
                        let shown = kit::elide(ui, name, ui.available_width() - 4.0, 11.5);
                        if !shown.is_empty() {
                            let r = ui.label(RichText::new(&shown).size(11.5).color(p.fg3));
                            if shown != name {
                                r.on_hover_text(name);
                            }
                        }
                    });
                };
                let room = ui
                    .horizontal(|ui| {
                        // Room for 15 digits (5.91666666666667) where there is some to spare.
                        let w = if ui.available_width() >= 520.0 { 150.0 } else { 110.0 };
                        let r = field(ui, p, ("tbu-pin", k), &mut pin.text, w, "0", bad, false);
                        changed |= r.changed();
                        if bad {
                            r.on_hover_text(t("Không đọc được số hay biểu thức. Ví dụ: 1234.5, 1,234.5, 1 234,5, 2e-3, 1920 / 3"));
                        }
                        let from_sym = units[pin.from].sym;
                        let (sr, _) = ui.allocate_exact_size(vec2(sym_w.max(text_w(ui, from_sym, sym_font()).ceil()), 30.0), Sense::hover());
                        ui.painter().text(sr.left_center(), egui::Align2::LEFT_CENTER, from_sym, sym_font(), p.fg2);
                        ui.label(RichText::new("=").color(p.fg3));
                        let shown = res.map(|x| fmt_num(x, dp, group)).unwrap_or_else(|| "—".into());
                        ui.add(egui::Label::new(RichText::new(&shown).monospace().size(13.0).color(p.accent)).selectable(true));
                        ui.label(RichText::new(to_sym).monospace().size(13.0).color(p.fg2));
                        // Too little room left for the buttons (narrow layout): they go on a line
                        // of their own instead of painting past the right edge.
                        let need = (if n > 1 { 5.0 } else { 4.0 }) * (24.0 + ui.spacing().item_spacing.x);
                        let room = ui.available_width() >= need;
                        if room {
                            buttons(ui);
                        }
                        room
                    })
                    .inner;
                if !room {
                    ui.horizontal(|ui| buttons(ui));
                }
                if k + 1 < n {
                    ui.add_space(2.0);
                }
            }
        });
        if changed {
            self.touch();
        }
        match act {
            Some(Act::Swap(k)) => {
                let pin = &mut self.pins[k];
                let res = pin.result(&css);
                std::mem::swap(&mut pin.from, &mut pin.to);
                if let Some(x) = res {
                    pin.text = value_text(x, dp);
                }
                self.touch();
            }
            Some(Act::Open(k)) => {
                let pin = self.pins[k].clone();
                self.cat = pin.cat;
                self.src.insert(pin.cat, Source { unit: pin.from, text: pin.text });
                self.focus_row = Some(pin.to);
                self.touch();
            }
            Some(Act::Unpin(k)) => {
                self.pins.remove(k);
                self.touch();
            }
            Some(Act::Up(k)) => {
                self.pins.swap(k, k - 1);
                self.touch();
            }
            None => {}
        }
    }

    fn download_card(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            // On two lines (the card beside the table) both labels take the wider one's width, so
            // the boxes line up.
            let font = || egui::FontId::proportional(12.0);
            let sp = ui.spacing().item_spacing.x;
            let (get_w, at_w) = (text_w(ui, t("Tải"), font()).ceil(), text_w(ui, t("ở tốc độ"), font()).ceil());
            let stacked = ui.available_width() < get_w + at_w + (90.0 + 96.0) * 2.0 + sp * 5.0 + 8.0;
            let label = |ui: &mut egui::Ui, s: &str, w: f32| {
                let (r, _) = ui.allocate_exact_size(vec2(if stacked { get_w.max(at_w) } else { w }, 30.0), Sense::hover());
                ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, s, font(), p.fg2);
            };
            label(ui, t("Tải"), get_w);
            let bad = read_value(&self.dl_size).map_or(!self.dl_size.trim().is_empty(), |v| v < 0.0);
            changed |= field(ui, p, "tbu-dl-size", &mut self.dl_size, 90.0, "4", bad, false).changed();
            changed |= unit_combo(ui, "tbu-dl-size-unit", Cat::Data, &mut self.dl_size_unit);
            // The speed goes to the next line whole (label, box and unit) when it does not fit.
            if stacked {
                ui.end_row();
            }
            label(ui, t("ở tốc độ"), at_w);
            let bad = read_value(&self.dl_rate).map_or(!self.dl_rate.trim().is_empty(), |v| v <= 0.0);
            changed |= field(ui, p, "tbu-dl-rate", &mut self.dl_rate, 90.0, "100", bad, false).changed();
            changed |= unit_combo(ui, "tbu-dl-rate-unit", Cat::Rate, &mut self.dl_rate_unit);
        });
        if changed {
            self.touch();
        }
        ui.add_space(8.0);
        let size = read_value(&self.dl_size);
        let rate = read_value(&self.dl_rate);
        match (size, rate) {
            (Some(s), Some(r)) if r > 0.0 && s >= 0.0 => {
                let secs = download_secs(to_base(Cat::Data, self.dl_size_unit, s, &self.css), to_base(Cat::Rate, self.dl_rate_unit, r, &self.css));
                let d = fmt_duration(secs);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("≈ {d}")).family(crate::theme::semibold()).size(18.0).color(p.accent));
                    ui.label(RichText::new(format!("({} s)", self.fmt(secs))).monospace().size(12.0).color(p.fg3));
                    if kit::icon_btn(ui, p, "copy", t("Sao chép")).clicked() {
                        copy(ui.ctx(), d.clone());
                    }
                });
                ui.label(RichText::new(t("Theo lý thuyết, chưa tính phần đệm giao thức (thực tế thường chậm hơn 5–10%).")).size(11.5).color(p.fg3));
            }
            (_, Some(r)) if r <= 0.0 => {
                ui.label(RichText::new(t("Tốc độ phải lớn hơn 0")).size(12.0).color(p.fg2));
            }
            (Some(s), _) if s < 0.0 => {
                ui.label(RichText::new(t("Dung lượng không được âm")).size(12.0).color(p.fg2));
            }
            _ => {
                ui.label(RichText::new(t("Nhập dung lượng và tốc độ để tính thời gian tải")).size(12.0).color(p.fg2));
            }
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // A change still waiting out the save delay is written now, before the app exits.
        if self.dirty.is_some() {
            self.save_now(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_steps_wrap() {
        assert_eq!(step_cat(Cat::Data, 1), Cat::Rate);
        assert_eq!(step_cat(Cat::Data, -1), Cat::Freq);
        assert_eq!(step_cat(Cat::Freq, 1), Cat::Data);
        assert_eq!(step_cat(Cat::Temp, 0), Cat::Temp);
        // Every category is reached once going round.
        let mut c = Cat::Data;
        let mut seen = Vec::new();
        for _ in 0..CATS.len() {
            seen.push(c);
            c = step_cat(c, 1);
        }
        assert_eq!(c, Cat::Data);
        assert_eq!(seen, CATS.to_vec());
    }

    #[test]
    fn grouped_and_minus_quantities() {
        assert_eq!(split_quantity("1 234 567 MB"), Some((1_234_567.0, "MB")));
        assert_eq!(split_quantity("1\u{202f}234.5 km"), Some((1234.5, "km")));
        assert_eq!(split_quantity("−5 C"), Some((-5.0, "C")));
        assert_eq!(split_quantity("1234 567 m"), Some((1234.0, "567 m")));
        assert_eq!(split_quantity("1.5 234 m"), Some((1.5, "234 m")));
        assert_eq!(split_quantity("5 12 m"), Some((5.0, "12 m")));
        assert!(close(qconv("−40 C in F").4, -40.0));
    }

    #[test]
    fn known_factors() {
        assert!(close(conv(Cat::Pressure, 1.0, "inHg", "mmHg"), 25.4));
        assert!(close(conv(Cat::Data, 1.0, "EiB", "PiB"), 1024.0));
        assert!(close(conv(Cat::Data, 1.0, "EB", "PB"), 1000.0));
        assert!(close(conv(Cat::Mass, 1.0, "lượng", "chỉ"), 10.0));
        assert!(close(conv(Cat::Mass, 5.0, "ct", "g"), 1.0));
        assert!(close(conv(Cat::Mass, 1.0, "mg", "µg"), 1000.0));
        assert!(close(conv(Cat::Mass, 14.0, "lb", "st"), 1.0));
        assert!(close(conv(Cat::Volume, 1.0, "imp gal", "L"), 4.54609));
        assert!(close(conv(Cat::Area, 1.0, "yd²", "ft²"), 9.0));
        assert!(close(conv(Cat::Energy, 1.0, "BTU", "J"), 1055.05585262));
        assert_eq!(qconv("2 tons in kg").4, 2000.0);
    }

    #[test]
    fn exact_conversions() {
        assert_eq!(conv(Cat::Temp, 273.16, "K", "°C"), 0.01);
        assert_eq!(conv(Cat::Temp, 32.018, "°F", "°C"), 0.01);
        assert_eq!(conv(Cat::Temp, 98.6, "°F", "°C"), 37.0);
        assert_eq!(conv(Cat::Temp, -459.67, "°F", "K"), 0.0);
        assert_eq!(conv(Cat::Temp, 0.0, "K", "°F"), -459.67);
        assert_eq!(conv(Cat::Length, 1.0, "mi", "ft"), 5280.0);
        assert_eq!(conv(Cat::Length, 0.3, "m", "cm"), 30.0);
        assert_eq!(conv(Cat::Time, 1.0, "ms", "ns"), 1e6);
        assert_eq!(conv(Cat::Mass, 2.0, "lb", "oz"), 32.0);
        assert!(close(conv(Cat::Pressure, 1.0, "atm", "Torr"), 760.0));
        assert_eq!(qconv("760 torr in atm").1, "Torr");
        let bytes = |s: &str| fmt_num(conv(Cat::Data, 1.0, s, "B"), 6, Group::Comma);
        assert_eq!(bytes("PiB"), "1,125,899,906,842,624");
        assert_eq!(bytes("EiB"), "1,152,921,504,606,846,976");
        assert_eq!(fmt_num(1e18 / 3.0, 6, Group::Comma), "3.333333e17");
        assert_eq!(fmt_duration(8.64e19), "1,000,000,000,000,000 d");
    }

    #[test]
    fn absolute_zero() {
        let c = css();
        let (cel, fah, kel) = (idx(Cat::Temp, "°C"), idx(Cat::Temp, "°F"), idx(Cat::Temp, "K"));
        assert!(below_absolute_zero(Cat::Temp, cel, -300.0, &c));
        assert!(!below_absolute_zero(Cat::Temp, cel, -273.15, &c));
        assert!(!below_absolute_zero(Cat::Temp, fah, -459.67, &c));
        assert!(below_absolute_zero(Cat::Temp, fah, -460.0, &c));
        assert!(below_absolute_zero(Cat::Temp, kel, -1.0, &c));
        assert!(!below_absolute_zero(Cat::Temp, kel, 0.0, &c));
        // Negative values elsewhere are fine.
        assert!(!below_absolute_zero(Cat::Length, 0, -5.0, &c));
    }

    fn css() -> CssCtx {
        CssCtx::default()
    }

    fn idx(cat: Cat, sym: &str) -> usize {
        cat.index_of(sym).unwrap_or_else(|| panic!("no unit {sym}"))
    }

    fn conv(cat: Cat, v: f64, a: &str, b: &str) -> f64 {
        convert(cat, idx(cat, a), idx(cat, b), v, &css())
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * a.abs().max(b.abs()).max(1.0)
    }

    #[test]
    fn units_are_well_formed() {
        for c in CATS {
            let us = c.units();
            assert!(!us.is_empty());
            for (i, un) in us.iter().enumerate() {
                assert_eq!(c.index_of(un.sym), Some(i), "duplicate symbol {} in {:?}", un.sym, c);
                if c != Cat::Temp && !(c == Cat::Css && matches!(un.sym, "rem" | "em" | "%" | "vw" | "vh")) {
                    assert!(un.factor > 0.0, "{} has no factor", un.sym);
                }
            }
            let (sym, val) = c.default_value();
            assert!(c.index_of(sym).is_some(), "default unit {sym} of {:?}", c);
            assert!(parse_number(val).is_some());
            assert_eq!(Cat::from_key(c.key()), Some(c));
        }
    }

    #[test]
    fn data_sizes() {
        assert!(close(conv(Cat::Data, 5.0, "GiB", "MB"), 5368.70912));
        assert!(close(conv(Cat::Data, 1.0, "KiB", "B"), 1024.0));
        assert!(close(conv(Cat::Data, 1.0, "GB", "MiB"), 953.67431640625));
        assert!(close(conv(Cat::Data, 1.0, "B", "bit"), 8.0));
        assert!(close(conv(Cat::Data, 1.0, "Gbit", "MB"), 125.0));
        assert!(close(conv(Cat::Data, 1.0, "TiB", "GiB"), 1024.0));
    }

    #[test]
    fn data_rates_and_download() {
        assert!(close(conv(Cat::Rate, 100.0, "Mbps", "MB/s"), 12.5));
        assert!(close(conv(Cat::Rate, 1.0, "Gbps", "Mbps"), 1000.0));
        assert!(close(conv(Cat::Rate, 1.0, "MiB/s", "kbps"), 8388.608));
        // 1 GB at 8 Mbps: 8e9 bits / 8e6 = 1000 s.
        assert!(close(download_secs(1e9, 8e6), 1000.0));
        assert!(download_secs(1.0, 0.0).is_infinite());
    }

    #[test]
    fn time_length_mass() {
        assert!(close(conv(Cat::Time, 1.5, "h", "min"), 90.0));
        assert!(close(conv(Cat::Time, 1.0, "d", "s"), 86400.0));
        assert!(close(conv(Cat::Time, 1.0, "yr", "d"), 365.2425));
        assert!(close(conv(Cat::Time, 1.0, "ms", "µs"), 1000.0));
        assert!(close(conv(Cat::Length, 1.0, "mi", "km"), 1.609344));
        assert!(close(conv(Cat::Length, 12.0, "in", "ft"), 1.0));
        assert!(close(conv(Cat::Length, 1.0, "nmi", "m"), 1852.0));
        assert!(close(conv(Cat::Mass, 1.0, "lb", "g"), 453.59237));
        assert!(close(conv(Cat::Mass, 16.0, "oz", "lb"), 1.0));
        assert!(close(conv(Cat::Mass, 1.0, "t", "kg"), 1000.0));
        assert!(close(conv(Cat::Mass, 3.0, "lạng", "g"), 300.0));
    }

    #[test]
    fn temperatures() {
        assert!(close(conv(Cat::Temp, 0.0, "°C", "°F"), 32.0));
        assert!(close(conv(Cat::Temp, 100.0, "°C", "°F"), 212.0));
        assert!(close(conv(Cat::Temp, -40.0, "°F", "°C"), -40.0));
        assert!(close(conv(Cat::Temp, 0.0, "K", "°C"), -273.15));
        assert!(close(conv(Cat::Temp, 72.0, "°F", "°C"), 200.0 / 9.0));
        assert!(close(conv(Cat::Temp, 491.67, "°R", "°C"), 0.0));
    }

    #[test]
    fn area_volume_speed() {
        assert!(close(conv(Cat::Area, 1.0, "ha", "m²"), 10_000.0));
        assert!(close(conv(Cat::Area, 1.0, "ac", "ft²"), 43_560.0));
        assert!(close(conv(Cat::Area, 1.0, "mi²", "ac"), 640.0));
        assert!(close(conv(Cat::Volume, 1.0, "gal", "L"), 3.785411784));
        assert!(close(conv(Cat::Volume, 1.0, "cup", "fl oz"), 8.0));
        assert!(close(conv(Cat::Volume, 1.0, "tbsp", "tsp"), 3.0));
        assert!(close(conv(Cat::Volume, 1.0, "m³", "L"), 1000.0));
        assert!(close(conv(Cat::Speed, 100.0, "km/h", "m/s"), 250.0 / 9.0));
        assert!(close(conv(Cat::Speed, 60.0, "mph", "km/h"), 96.56064));
        assert!(close(conv(Cat::Speed, 1.0, "kn", "km/h"), 1.852));
    }

    #[test]
    fn css_units() {
        assert!(close(conv(Cat::Css, 1.0, "rem", "px"), 16.0));
        assert!(close(conv(Cat::Css, 24.0, "px", "em"), 1.5));
        assert!(close(conv(Cat::Css, 150.0, "%", "px"), 24.0));
        assert!(close(conv(Cat::Css, 12.0, "pt", "px"), 16.0));
        assert!(close(conv(Cat::Css, 1.0, "in", "pt"), 72.0));
        assert!(close(conv(Cat::Css, 10.0, "vw", "px"), 192.0));
        assert!(close(conv(Cat::Css, 50.0, "vh", "px"), 540.0));
        assert!(close(conv(Cat::Css, 2.54, "cm", "in"), 1.0));
        let ctx = CssCtx { font: 10.0, vw: 390.0, vh: 844.0 };
        let (rem, px, vw) = (idx(Cat::Css, "rem"), idx(Cat::Css, "px"), idx(Cat::Css, "vw"));
        assert!(close(convert(Cat::Css, rem, px, 2.0, &ctx), 20.0));
        assert!(close(convert(Cat::Css, px, vw, 39.0, &ctx), 10.0));
    }

    #[test]
    fn angle_pressure_energy_freq() {
        assert!(close(conv(Cat::Angle, std::f64::consts::PI, "rad", "deg"), 180.0));
        assert!(close(conv(Cat::Angle, 1.0, "turn", "grad"), 400.0));
        assert!(close(conv(Cat::Angle, 1.0, "deg", "arcsec"), 3600.0));
        assert!(close(conv(Cat::Pressure, 1.0, "atm", "kPa"), 101.325));
        assert!(close(conv(Cat::Pressure, 1.0, "bar", "psi"), 14.503773773));
        assert!((conv(Cat::Pressure, 1.0, "atm", "mmHg") - 760.0).abs() < 1e-3);
        assert!(close(conv(Cat::Energy, 1.0, "kWh", "MJ"), 3.6));
        assert!(close(conv(Cat::Energy, 1.0, "kcal", "kJ"), 4.184));
        assert!(close(conv(Cat::Freq, 3000.0, "rpm", "Hz"), 50.0));
        assert!(close(conv(Cat::Freq, 2.4, "GHz", "MHz"), 2400.0));
    }

    #[test]
    fn round_trips() {
        let c = css();
        for cat in CATS {
            for a in 0..cat.units().len() {
                for b in 0..cat.units().len() {
                    let v = 37.25;
                    let back = convert(cat, b, a, convert(cat, a, b, v, &c), &c);
                    assert!(close(back, v), "{:?} {} -> {}", cat, cat.units()[a].sym, cat.units()[b].sym);
                }
            }
        }
    }

    #[test]
    fn parses_numbers() {
        assert_eq!(parse_number("1234.5"), Some(1234.5));
        assert_eq!(parse_number("1,234.5"), Some(1234.5));
        assert_eq!(parse_number("1.234,5"), Some(1234.5));
        assert_eq!(parse_number("1 234,5"), Some(1234.5));
        assert_eq!(parse_number("1,5"), Some(1.5));
        assert_eq!(parse_number("1,234"), Some(1234.0));
        assert_eq!(parse_number("-12,345"), Some(-12345.0));
        // Separators that cannot group thousands are not dropped.
        assert_eq!(parse_number("1,2,3"), None);
        assert_eq!(parse_number("1.2.3"), None);
        assert_eq!(parse_number("1,5.3"), None);
        assert_eq!(parse_number("1.234.567,89"), Some(1_234_567.89));
        assert_eq!(parse_number("12,34,567"), Some(1_234_567.0));
        // Not thousands: a decimal comma with three decimals.
        assert_eq!(parse_number("0,125"), Some(0.125));
        assert_eq!(parse_number("-0,125"), Some(-0.125));
        assert_eq!(parse_number(",125"), Some(0.125));
        assert_eq!(parse_number("12345,678"), Some(12345.678));
        assert_eq!(parse_number("1,234,567"), Some(1_234_567.0));
        assert_eq!(parse_number("1.234.567"), Some(1_234_567.0));
        assert_eq!(parse_number("-2e-3"), Some(-0.002));
        assert_eq!(parse_number("+7"), Some(7.0));
        assert_eq!(parse_number("−3"), Some(-3.0));
        assert_eq!(parse_number("1_000"), Some(1000.0));
        assert_eq!(parse_number(".5"), Some(0.5));
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number("inf"), None);
        assert_eq!(parse_number("NaN"), None);
        assert_eq!(parse_number("1e999"), None);
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(fmt_num(0.0, 6, Group::Comma), "0");
        assert_eq!(fmt_num(5368.70912, 6, Group::Comma), "5,368.70912");
        assert_eq!(fmt_num(0.1 + 0.2, 12, Group::Comma), "0.3");
        assert_eq!(fmt_num(1_234_567.0, 2, Group::Comma), "1,234,567");
        assert_eq!(fmt_num(1_234_567.0, 2, Group::None), "1234567");
        assert_eq!(fmt_num(1_234_567.891, 2, Group::Space), "1\u{202f}234\u{202f}567.89");
        assert_eq!(fmt_num(-1234.5, 6, Group::Comma), "-1,234.5");
        assert_eq!(fmt_num(22.222222222222, 6, Group::Comma), "22.222222");
        assert_eq!(fmt_num(22.222222222222, 2, Group::Comma), "22.22");
        assert_eq!(fmt_num(2.6, 0, Group::Comma), "3");
        assert_eq!(fmt_num(100.0, 0, Group::Comma), "100");
        // Small values keep four significant digits whatever the decimals.
        assert_eq!(fmt_num(0.000123456, 2, Group::Comma), "0.0001235");
        // No 1e-7 noise, scientific only when tiny or huge.
        assert_eq!(fmt_num(1e-7, 6, Group::Comma), "1e-7");
        assert_eq!(fmt_num(1.602176634e-19, 6, Group::Comma), "1.602177e-19");
        assert_eq!(fmt_num(1e18, 6, Group::Comma), "1e18");
        assert_eq!(fmt_num(f64::NAN, 6, Group::Comma), "—");
        assert_eq!(fmt_num(999_999_999_999_999.0, 0, Group::None), "999999999999999");
    }

    #[test]
    fn formats_durations() {
        assert_eq!(fmt_duration(0.85), "850 ms");
        assert_eq!(fmt_duration(42.5), "42.5 s");
        assert_eq!(fmt_duration(400.0), "6 min 40 s");
        assert_eq!(fmt_duration(3600.0), "1 h");
        assert_eq!(fmt_duration(93_784.0), "1 d 2 h 3 min");
        assert_eq!(fmt_duration(86400.0 * 2.0 + 5.0), "2 d");
        assert_eq!(fmt_duration(f64::INFINITY), "—");
        // Just under a unit: shown in the next one, not as "60 s" or "1,000 ms".
        assert_eq!(fmt_duration(59.996), "1 min");
        assert_eq!(fmt_duration(0.999_996), "1 s");
        assert_eq!(fmt_duration(59.99), "59.99 s");
    }

    #[test]
    fn rounding_and_expressions() {
        // Half away from zero, like people round (Rust's `{:.0}` turns 2.5 into 2).
        assert_eq!(fmt_num(2.5, 0, Group::Comma), "3");
        assert_eq!(fmt_num(-2.5, 0, Group::Comma), "-3");
        assert_eq!(fmt_num(1.005, 2, Group::Comma), "1.01");
        assert_eq!(fmt_num(1234.5, 0, Group::Comma), "1,235");
        assert_eq!(fmt_num(0.99999999, 2, Group::Comma), "1");
        assert_eq!(fmt_num(-0.00049, 0, Group::Comma), "-0.00049");
        // A value field takes a number first, then arithmetic.
        assert_eq!(read_value("1,234.5"), Some(1234.5));
        assert_eq!(read_value("1,5"), Some(1.5));
        assert_eq!(read_value("1920 / 3"), Some(640.0));
        assert_eq!(read_value("2 ** 10"), Some(1024.0));
        assert_eq!(read_value("(5 + 3) * 1.5"), Some(12.0));
        assert_eq!(read_value("1 / 0"), None);
        assert_eq!(read_value("pi"), None);
        assert_eq!(read_value("1 +"), None);
        assert_eq!(read_value(""), None);
        let pin = Pin { cat: Cat::Length, from: idx(Cat::Length, "km"), to: idx(Cat::Length, "m"), text: "1.5 * 2".into() };
        assert_eq!(pin.result(&css()), Some(3000.0));
    }

    fn q(s: &str) -> Quick {
        quick(s, &css()).unwrap().unwrap_or_else(|e| panic!("{s}: {e:?}"))
    }

    fn qconv(s: &str) -> (Cat, &'static str, &'static str, f64, f64) {
        match q(s) {
            Quick::Convert { cat, from, to, value, result } => (cat, cat.units()[from].sym, cat.units()[to].sym, value, result),
            other => panic!("{s}: {other:?}"),
        }
    }

    #[test]
    fn quick_examples() {
        let (c, f, t, v, r) = qconv("5 GiB in MB");
        assert_eq!((c, f, t, v), (Cat::Data, "GiB", "MB", 5.0));
        assert!(close(r, 5368.70912));
        let (c, f, t, _, r) = qconv("72 F to C");
        assert_eq!((c, f, t), (Cat::Temp, "°F", "°C"));
        assert!(close(r, 200.0 / 9.0));
        let (c, f, t, v, r) = qconv("1.5h in min");
        assert_eq!((c, f, t, v), (Cat::Time, "h", "min", 1.5));
        assert!(close(r, 90.0));
        let (c, _, _, _, r) = qconv("100 km/h to mph");
        assert_eq!(c, Cat::Speed);
        assert!(close(r, 62.13711922373339));
        let (c, f, t, _, _) = qconv("72°F->°C");
        assert_eq!((c, f, t), (Cat::Temp, "°F", "°C"));
        let (c, _, _, v, _) = qconv("1,024 MiB = GiB");
        assert_eq!((c, v), (Cat::Data, 1024.0));
        let (c, _, _, _, r) = qconv("2 giờ sang phút");
        assert_eq!(c, Cat::Time);
        assert!(close(r, 120.0));
    }

    #[test]
    fn quick_resolves_ambiguous_units() {
        // "in" is both the keyword and the inch.
        let (c, f, t, _, r) = qconv("5 in in cm");
        assert_eq!((c, f, t), (Cat::Length, "in", "cm"));
        assert!(close(r, 12.7));
        // pt is a CSS point next to px, a US pint next to litres.
        assert_eq!(qconv("12pt in px").0, Cat::Css);
        assert_eq!(qconv("2 pt to L").0, Cat::Volume);
        // m is a metre, but a minute next to seconds.
        assert_eq!(qconv("5 m to ft").0, Cat::Length);
        let (c, f, _, _, r) = qconv("5m in s");
        assert_eq!((c, f), (Cat::Time, "min"));
        assert!(close(r, 300.0));
        // Case: Mb is a megabit, MB and mb a megabyte.
        assert_eq!(qconv("8 Mb in MB").1, "Mbit");
        assert_eq!(qconv("8 mb in kb").1, "MB");
        // A plural spelling.
        assert_eq!(qconv("3 Hours in minutes").1, "h");
    }

    #[test]
    fn quick_download_and_show() {
        match q("5 GB at 100 Mbps") {
            Quick::Download { secs, .. } => assert!(close(secs, 400.0)),
            other => panic!("{other:?}"),
        }
        match q("700 MiB @ 2 MB/s") {
            Quick::Download { secs, .. } => assert!(close(secs, 700.0 * 1_048_576.0 / 2e6)),
            other => panic!("{other:?}"),
        }
        match q("5 GiB") {
            Quick::Show { cat, unit, value } => {
                assert_eq!((cat, cat.units()[unit].sym, value), (Cat::Data, "GiB", 5.0));
                let nice = nice_units(cat, unit, value, &css());
                assert!(!nice.is_empty() && nice.len() <= 3);
                assert!(nice.iter().all(|(_, x)| (1.0..10_000.0).contains(x)));
            }
            other => panic!("{other:?}"),
        }
        // A size in exponent form is still a number, eV is not an exponent.
        match q("5eV") {
            Quick::Show { cat, value, .. } => assert_eq!((cat, value), (Cat::Energy, 5.0)),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn quick_compound_quantities() {
        let (c, f, t, v, r) = qconv("5 ft 11 in to cm");
        assert_eq!((c, f, t), (Cat::Length, "ft", "cm"));
        assert!(close(v, 5.0 + 11.0 / 12.0));
        assert!(close(r, 180.34));
        let (c, f, _, _, r) = qconv("1 h 30 min in min");
        assert_eq!((c, f), (Cat::Time, "h"));
        assert!(close(r, 90.0));
        assert!(close(qconv("1h 30min in min").4, 90.0));
        assert!(close(qconv("-1 h 30 min in min").4, -90.0));
        assert!(close(qconv("2 lb 3 oz to g").4, 2.0 * 453.59237 + 3.0 * 28.349523125));
        // "m" is a minute next to seconds, as for a single quantity.
        assert!(close(qconv("2 m 30 s in s").4, 150.0));
        // What the download time shows reads back.
        assert!(close(qconv(&format!("{} to s", fmt_duration(93_784.0))).4, 93_780.0));
        match q("5 ft 11 in") {
            Quick::Show { cat, unit, value } => {
                assert_eq!((cat, cat.units()[unit].sym), (Cat::Length, "ft"));
                assert!(close(value, 5.0 + 11.0 / 12.0));
            }
            other => panic!("{other:?}"),
        }
        // Units that are not of one kind, temperatures, and a bare trailing number do not add up.
        assert_eq!(compound_quantity("5 kg 3 m", &css()), None);
        assert_eq!(compound_quantity("5 C 3 F", &css()), None);
        assert_eq!(compound_quantity("5 ft 11", &css()), None);
        assert_eq!(compound_quantity("5 ft", &css()), None);
        assert!(matches!(quick("5 ft 11 in to kg", &css()), Some(Err(QErr::Mismatch(_, _)))));
        // Units written with spaces or digits stay whole.
        let (_, f, _, _, r) = qconv("1 fl oz 2 tbsp in mL");
        assert_eq!(f, "fl oz");
        assert!(close(r, 29.5735295625 + 2.0 * 14.78676478125));
        // Old single-quantity lines are unchanged.
        assert_eq!(qconv("1,024 MiB = GiB").3, 1024.0);
        assert_eq!(qconv("5 in in cm").1, "in");
    }

    #[test]
    fn quick_errors() {
        assert_eq!(quick("   ", &css()), None);
        assert_eq!(quick("hello", &css()), Some(Err(QErr::NoNumber)));
        assert_eq!(quick("5", &css()), Some(Err(QErr::NoUnit)));
        assert!(matches!(quick("5 foo in MB", &css()), Some(Err(QErr::Unknown(u))) if u == "foo"));
        assert!(matches!(quick("5 MB in bar2", &css()), Some(Err(QErr::Unknown(_)))));
        assert!(matches!(quick("5 kg in m", &css()), Some(Err(QErr::Mismatch(_, _)))));
    }

    #[test]
    fn quick_non_ascii_never_panics() {
        // "İ" lowercases to 3 bytes, the Kelvin sign "K" to 1: offsets must stay on boundaries.
        for s in ["İİ in K", "İİ in \u{212A}", "\u{212A}\u{212A} in m", "5 İ to K", "5 ẞ in ß", "5 Ω → İİ", "ﬀ @ İ", "5 ǅ sang ǆ", "5 GiB İN MB", "5 m THÀNH cm", "Σ in ς"] {
            let _ = quick(s, &css());
        }
        // Words still match whatever their case, and after a letter whose lowercase changes length.
        let (c, f, t, _, _) = qconv("5 GiB IN MB");
        assert_eq!((c, f, t), (Cat::Data, "GiB", "MB"));
        let (c, _, t, _, _) = qconv("5 m THÀNH cm");
        assert_eq!((c, t), (Cat::Length, "cm"));
        assert_eq!(separators(" İİ in \u{212A} ", &CONVERT_WORDS, &CONVERT_SYMBOLS), vec![(5, 9)]);
        assert_eq!(starts_with_ci("VỚI x", "với"), Some("VỚI".len()));
        assert_eq!(starts_with_ci("vo", "với"), None);
    }

    #[test]
    fn lookup_prefers_symbols() {
        assert_eq!(lookup("m").first(), Some(&(Cat::Length, idx(Cat::Length, "m"))));
        assert!(lookup("m").contains(&(Cat::Time, idx(Cat::Time, "min"))));
        assert_eq!(lookup("KB").first(), Some(&(Cat::Data, idx(Cat::Data, "kB"))));
        assert_eq!(lookup("kib").first(), Some(&(Cat::Data, idx(Cat::Data, "KiB"))));
        assert_eq!(lookup("mbps").first(), Some(&(Cat::Rate, idx(Cat::Rate, "Mbps"))));
        assert_eq!(lookup("MBps").first(), Some(&(Cat::Rate, idx(Cat::Rate, "MB/s"))));
        assert!(lookup("").is_empty());
        assert!(lookup("zzz").is_empty());
    }

    #[test]
    fn saved_round_trip() {
        let mut s = Saved::default();
        s.category = "temp".into();
        s.values.insert("temp".into(), SavedValue { unit: "°F".into(), value: "72".into() });
        s.css.font = 10.0;
        let text = serde_json::to_string(&s).unwrap();
        let back: Saved = serde_json::from_str(&text).unwrap();
        assert_eq!(back.category, "temp");
        assert_eq!(back.values["temp"].unit, "°F");
        assert_eq!(back.css.font, 10.0);
        // An old or partial file still loads.
        let partial: Saved = serde_json::from_str("{\"category\":\"css\"}").unwrap();
        assert_eq!(partial.precision, 6);
        assert_eq!(partial.css, CssCtx::default());
        assert!(partial.pins.is_empty() && partial.history.is_empty());
    }

    fn pin(cat: Cat, a: &str, b: &str, v: &str) -> Pin {
        Pin { cat, from: idx(cat, a), to: idx(cat, b), text: v.into() }
    }

    #[test]
    fn pins_dedupe_and_cap() {
        let mut pins = Vec::new();
        assert!(add_pin(&mut pins, pin(Cat::Data, "GiB", "MB", "5")));
        // The same conversion again, whatever its value, is not pinned twice.
        assert!(!add_pin(&mut pins, pin(Cat::Data, "GiB", "MB", "7")));
        // The other direction is another conversion.
        assert!(add_pin(&mut pins, pin(Cat::Data, "MB", "GiB", "5")));
        // A unit into itself is not worth pinning.
        assert!(!add_pin(&mut pins, pin(Cat::Data, "MB", "MB", "1")));
        assert_eq!(pins.len(), 2);
        assert_eq!(pins[0].cat.units()[pins[0].from].sym, "MB");
        let len = Cat::Length.units().len();
        for a in 0..len {
            for b in 0..len {
                add_pin(&mut pins, Pin { cat: Cat::Length, from: a, to: b, text: "1".into() });
            }
        }
        assert_eq!(pins.len(), MAX_PINS);
    }

    #[test]
    fn pin_results_and_saving() {
        let p = pin(Cat::Temp, "°F", "°C", "72");
        assert!(close(p.result(&css()).unwrap(), 200.0 / 9.0));
        assert_eq!(pin(Cat::Temp, "°F", "°C", "abc").result(&css()), None);
        assert_eq!(pin(Cat::Temp, "°F", "°C", "").result(&css()), None);
        let s = pin_to_saved(&p);
        assert_eq!((s.cat.as_str(), s.from.as_str(), s.to.as_str(), s.value.as_str()), ("temp", "°F", "°C", "72"));
        assert_eq!(pin_from_saved(&s), Some(p));
        // A unit that no longer exists drops the pin instead of panicking.
        assert_eq!(pin_from_saved(&SavedPin { cat: "temp".into(), from: "°X".into(), to: "°C".into(), value: "1".into() }), None);
        assert_eq!(pin_from_saved(&SavedPin { cat: "nope".into(), from: "m".into(), to: "km".into(), value: "1".into() }), None);
        let mut saved = Saved::default();
        saved.pins.push(s);
        saved.history.push("5 GiB in MB".into());
        let back: Saved = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(back.pins, saved.pins);
        assert_eq!(back.history, saved.history);
    }

    #[test]
    fn field_values_keep_precision() {
        // The rounded text when it reads back exactly, else the full value.
        assert_eq!(value_text(5.0, 6), "5");
        assert_eq!(value_text(1234.5, 2), "1234.5");
        assert_eq!(value_text(-90.0, 0), "-90");
        assert_eq!(value_text(5.0 + 11.0 / 12.0, 6), "5.91666666666667");
        assert_eq!(value_text(2.0 / 3.0, 2), "0.666666666666667");
        assert!(close(read_value(&value_text(1.0 / 3.0, 0)).unwrap(), 1.0 / 3.0));
        // A compound quantity opened in the table converts to the right value.
        let (c, f, t, v, _) = qconv("5 ft 11 in to cm");
        let back = convert(c, idx(c, f), idx(c, t), read_value(&value_text(v, 6)).unwrap(), &css());
        assert!(close(back, 180.34), "{back}");
    }

    #[test]
    fn swapping_the_quick_box() {
        let (c, f, t, _, r) = qconv("5 ft 11 in to cm");
        let s = swapped_query(c, idx(c, f), idx(c, t), r, 6);
        assert_eq!(s, "180.34 cm in ft");
        let (c2, f2, t2, _, r2) = qconv(&s);
        assert_eq!((c2, f2, t2), (Cat::Length, "cm", "ft"));
        assert!(close(r2, 5.0 + 11.0 / 12.0));
        // "in" is both the keyword and the inch.
        let (c, f, t, _, r) = qconv("5 in in cm");
        let (c2, f2, t2, _, r2) = qconv(&swapped_query(c, idx(c, f), idx(c, t), r, 6));
        assert_eq!((c2, f2, t2), (Cat::Length, "cm", "in"));
        assert!(close(r2, 5.0));
        let (c, f, t, _, r) = qconv("72 F to C");
        let (_, f2, t2, _, r2) = qconv(&swapped_query(c, idx(c, f), idx(c, t), r, 6));
        assert_eq!((f2, t2), ("°C", "°F"));
        assert!(close(r2, 72.0));
    }

    #[test]
    fn power_units() {
        assert!(close(conv(Cat::Power, 1.0, "hp", "W"), 745.6998715822702));
        assert!(close(conv(Cat::Power, 100.0, "PS", "kW"), 73.549875));
        assert!(close(conv(Cat::Power, 1.0, "kW", "BTU/h"), 3_600_000.0 / 1055.05585262));
        assert!(close(conv(Cat::Power, 1.0, "kcal/h", "W"), 4184.0 / 3600.0));
        assert!(close(conv(Cat::Power, 1.0, "hp", "ft·lbf/s"), 550.0));
        let (c, f, t, _, r) = qconv("150 CV to kW");
        assert_eq!((c, f, t), (Cat::Power, "PS", "kW"));
        assert!(close(r, 110.3248125));
        assert_eq!(qconv("5 W in hp").0, Cat::Power);
        // "w" stays a week, as before Power existed.
        assert_eq!(qconv("2 w in d").0, Cat::Time);
        // Frequency is still the last category.
        assert_eq!(step_cat(Cat::Power, 1), Cat::Freq);
    }

    #[test]
    fn quick_overflow_and_absolute_zero() {
        // 1e300 PB is 8e315 bits: past f64, an error instead of "—" (and "inf" on swap).
        assert_eq!(quick("1e300 PB in bit", &css()), Some(Err(QErr::TooLarge)));
        assert!(matches!(quick("1e290 PB in GB", &css()), Some(Ok(Quick::Convert { .. }))));
        assert!(quick_below_zero(&q("-300 C in F"), &css()));
        assert!(quick_below_zero(&q("-500 F"), &css()));
        assert!(!quick_below_zero(&q("-40 C in F"), &css()));
        assert!(!quick_below_zero(&q("-5 m in ft"), &css()));
        assert!(!quick_below_zero(&q("5 GB at 100 Mbps"), &css()));
    }

    #[test]
    fn history_list() {
        let mut h = Vec::new();
        for i in 0..15 {
            push_history(&mut h, &format!("{i} m in ft"));
        }
        push_history(&mut h, " 7 m in ft ");
        push_history(&mut h, "   ");
        assert_eq!(h.len(), MAX_HISTORY);
        assert_eq!(h[0], "7 m in ft");
        assert_eq!(h.iter().filter(|x| *x == "7 m in ft").count(), 1);
    }

    #[test]
    fn all_units_table() {
        let c = css();
        let rows = all_rows(Cat::Data, idx(Cat::Data, "GiB"), 1.0, &c);
        assert_eq!(rows.len(), Cat::Data.units().len());
        let mib = rows.iter().find(|r| r.0 == idx(Cat::Data, "MiB")).unwrap();
        assert!(close(mib.1, 1024.0));
        let tsv = rows_tsv(Cat::Data, &rows, 6, |n| n.to_string());
        assert_eq!(tsv.lines().count(), rows.len());
        assert!(tsv.lines().any(|l| l == "1024\tMiB\tMebibyte"));
        assert!(tsv.lines().any(|l| l == "1073741824\tB\tByte"));
        // Temperatures convert with offsets, not factors.
        let rows = all_rows(Cat::Temp, idx(Cat::Temp, "°C"), 100.0, &c);
        assert!(rows.iter().any(|r| r.0 == idx(Cat::Temp, "°F") && close(r.1, 212.0)));
    }
}
