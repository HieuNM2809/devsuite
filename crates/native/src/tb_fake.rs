//! Toolbox page "Dữ liệu mẫu": fake test data. The user lists columns (a name and a type with its
//! parameters), a row count and an output format (JSON array, NDJSON, CSV, SQL INSERT for MySQL /
//! PostgreSQL / SQLite, Markdown table) and generates. Everything comes from a seeded RNG, so the
//! same seed and columns give the same data again; each cell has its own stream, so editing one
//! column leaves the others as they were. Generation runs on its own thread with progress and
//! cancel; the first 50 rows show in a table. Column sets are kept in native-tb-fake.json and
//! can be exported to / imported from a JSON file. Phones, addresses and companies follow a data
//! locale: Vietnam, or the US (fictional 555-01xx numbers).

use crate::i18n::{t, tf};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

// ======================================================================================
// RNG
// ======================================================================================

/// SplitMix64: small, fast, good enough for test data and fully reproducible.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in 0..n (0 when n is 0), without modulo bias worth speaking of.
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        ((self.next_u64() as u128 * n as u128) >> 64) as u64
    }

    /// A number in lo..=hi (lo <= hi).
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        let span = (hi as i128 - lo as i128) as u128 + 1;
        if span > u64::MAX as u128 {
            return self.next_u64() as i64;
        }
        (lo as i128 + self.below(span as u64) as i128) as i64
    }

    pub fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len() as u64) as usize]
    }

    /// True with the given chance in percent.
    pub fn chance(&mut self, pct: u8) -> bool {
        self.below(100) < pct as u64
    }
}

/// The seed of one cell's stream: the same (seed, row, lane) always gives the same stream.
fn lane_seed(seed: u64, row: u64, lane: u64) -> u64 {
    let a = Rng::new(seed ^ row.wrapping_mul(0xD6E8_FEB8_6659_FD93)).next_u64();
    Rng::new(a ^ lane.wrapping_mul(0xA076_1D64_78BD_642F).wrapping_add(lane)).next_u64()
}

/// A seed from what the user typed: a number is used as is, other text is hashed (FNV-1a), so
/// "demo" works as a seed too. None for empty text.
pub fn seed_from_text(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    Some(h)
}

/// A fresh seed from the clock, kept to 9 digits so it is easy to read and retype.
pub fn fresh_seed() -> u64 {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    Rng::new(n).next_u64() % 1_000_000_000
}

// ======================================================================================
// Built-in word lists
// ======================================================================================

const VI_SURNAMES: &[&str] = &[
    "Nguyễn", "Nguyễn", "Nguyễn", "Nguyễn", "Trần", "Trần", "Lê", "Lê", "Phạm", "Phạm", "Hoàng", "Huỳnh", "Phan", "Vũ", "Võ", "Đặng", "Bùi", "Đỗ", "Hồ", "Ngô", "Dương", "Lý", "Trương", "Đinh",
];
const VI_MID_MALE: &[&str] = &["Văn", "Hữu", "Đức", "Minh", "Quang", "Thành", "Công", "Anh", "Gia", "Quốc", "Tuấn", "Xuân"];
const VI_MID_FEMALE: &[&str] = &["Thị", "Ngọc", "Thu", "Thanh", "Kim", "Phương", "Mai", "Bảo", "Hồng", "Khánh", "Minh", "Diệu"];
const VI_GIVEN_MALE: &[&str] = &[
    "An", "Bình", "Cường", "Dũng", "Đạt", "Hải", "Hiếu", "Hùng", "Huy", "Khang", "Khoa", "Kiên", "Long", "Lâm", "Minh", "Nam", "Nghĩa", "Phúc", "Quân", "Sơn", "Tài", "Thắng", "Trung", "Tuấn", "Việt", "Vinh",
];
const VI_GIVEN_FEMALE: &[&str] = &[
    "Anh", "Châu", "Chi", "Dung", "Giang", "Hà", "Hạnh", "Hằng", "Hoa", "Hương", "Lan", "Linh", "Loan", "Mai", "My", "Ngân", "Nhung", "Oanh", "Phương", "Quyên", "Thảo", "Trang", "Uyên", "Vy", "Yến",
];
const EN_FIRST_MALE: &[&str] = &["James", "John", "Robert", "Michael", "William", "David", "Richard", "Joseph", "Thomas", "Charles", "Daniel", "Matthew", "Andrew", "Henry", "Ethan", "Lucas"];
const EN_FIRST_FEMALE: &[&str] = &["Mary", "Patricia", "Jennifer", "Linda", "Elizabeth", "Barbara", "Susan", "Jessica", "Sarah", "Karen", "Emily", "Olivia", "Emma", "Grace", "Chloe", "Sophia"];
const EN_LAST: &[&str] = &[
    "Smith", "Johnson", "Williams", "Brown", "Jones", "Garcia", "Miller", "Davis", "Wilson", "Anderson", "Taylor", "Thomas", "Moore", "Martin", "Jackson", "White", "Harris", "Clark", "Lewis", "Walker", "Young", "King",
];

/// Mobile prefixes in use in Vietnam (Viettel, Vinaphone, MobiFone, Vietnamobile, Gmobile).
const VN_PREFIXES: &[&str] = &[
    "032", "033", "034", "035", "036", "037", "038", "039", "056", "058", "059", "070", "076", "077", "078", "079", "081", "082", "083", "084", "085", "086", "088", "089", "090", "091", "092",
    "093", "094", "096", "097", "098", "099",
];

const VN_STREETS: &[&str] = &[
    "Lê Lợi", "Nguyễn Huệ", "Trần Hưng Đạo", "Hai Bà Trưng", "Lý Thường Kiệt", "Điện Biên Phủ", "Nguyễn Trãi", "Lê Duẩn", "Phan Chu Trinh", "Quang Trung", "Hùng Vương", "Võ Văn Tần",
    "Nguyễn Văn Cừ", "Bạch Đằng", "Cách Mạng Tháng Tám", "Lê Văn Sỹ", "Nguyễn Thị Minh Khai", "Trần Phú", "Phạm Văn Đồng", "Hoàng Diệu",
];

/// Province → districts → wards: a small list, but every address it makes is coherent.
const VN_PLACES: &[(&str, &[(&str, &[&str])])] = &[
    (
        "Hà Nội",
        &[
            ("Quận Ba Đình", &["Phường Kim Mã", "Phường Ngọc Hà", "Phường Liễu Giai"]),
            ("Quận Cầu Giấy", &["Phường Dịch Vọng", "Phường Nghĩa Đô", "Phường Yên Hòa"]),
            ("Quận Đống Đa", &["Phường Láng Hạ", "Phường Ô Chợ Dừa", "Phường Kim Liên"]),
            ("Quận Hoàn Kiếm", &["Phường Hàng Bạc", "Phường Tràng Tiền", "Phường Hàng Trống"]),
        ],
    ),
    (
        "TP. Hồ Chí Minh",
        &[
            ("Quận 1", &["Phường Bến Nghé", "Phường Bến Thành", "Phường Đa Kao"]),
            ("Quận 3", &["Phường Võ Thị Sáu", "Phường 9", "Phường 14"]),
            ("Quận Bình Thạnh", &["Phường 25", "Phường 22", "Phường 13"]),
            ("TP. Thủ Đức", &["Phường Thảo Điền", "Phường Linh Trung", "Phường Hiệp Phú"]),
        ],
    ),
    (
        "Đà Nẵng",
        &[("Quận Hải Châu", &["Phường Thạch Thang", "Phường Hòa Cường Bắc", "Phường Phước Ninh"]), ("Quận Sơn Trà", &["Phường An Hải Bắc", "Phường Mân Thái", "Phường Phước Mỹ"])],
    ),
    ("Hải Phòng", &[("Quận Lê Chân", &["Phường An Biên", "Phường Dư Hàng"]), ("Quận Ngô Quyền", &["Phường Máy Tơ", "Phường Lạch Tray"])]),
    ("Cần Thơ", &[("Quận Ninh Kiều", &["Phường An Hòa", "Phường Xuân Khánh", "Phường Tân An"]), ("Quận Cái Răng", &["Phường Lê Bình", "Phường Hưng Phú"])]),
    ("Khánh Hòa", &[("TP. Nha Trang", &["Phường Lộc Thọ", "Phường Vĩnh Hải", "Phường Phước Hòa"])]),
];

const CO_KINDS: &[&str] = &["Công ty TNHH", "Công ty TNHH", "Công ty Cổ phần", "Công ty Cổ phần", "Tập đoàn", "Doanh nghiệp tư nhân"];
const CO_FIELDS: &[&str] = &["Thương mại", "Công nghệ", "Xây dựng", "Dịch vụ", "Logistics", "Thực phẩm", "Giải pháp Phần mềm", "Đầu tư", "Du lịch", "Dược phẩm", "Nội thất", "Truyền thông"];
const CO_NAMES: &[&str] = &[
    "Minh Phát", "An Khang", "Hưng Thịnh", "Sao Việt", "Đại Dương", "Thiên Long", "Phú Gia", "Tân Á", "Hoàng Long", "Bình Minh", "Việt Tiến", "Trường Sơn", "Nam Á", "Kim Cương", "Hòa Bình", "Phương Đông",
];

const LOREM: &[&str] = &[
    "lorem", "ipsum", "dolor", "sit", "amet", "consectetur", "adipiscing", "elit", "sed", "do", "eiusmod", "tempor", "incididunt", "ut", "labore", "et", "dolore", "magna", "aliqua", "enim",
    "ad", "minim", "veniam", "quis", "nostrud", "exercitation", "ullamco", "laboris", "nisi", "aliquip", "ex", "ea", "commodo", "consequat", "duis", "aute", "irure", "in", "reprehenderit",
    "voluptate", "velit", "esse", "cillum", "fugiat", "nulla", "pariatur", "excepteur", "sint", "occaecat", "cupidatat", "non", "proident", "sunt", "culpa", "qui", "officia", "deserunt",
    "mollit", "anim", "id", "est", "laborum",
];

/// Vietnamese sentences are put together from these: a time, who, and what they do (no tense
/// words, so any three fit).
const VI_TIMES: &[&str] = &["Sáng nay", "Chiều nay", "Tối qua", "Hôm qua", "Cuối tuần này", "Đầu tháng", "Mỗi sáng thứ hai", "Sau giờ làm", "Trước giờ nghỉ trưa", "Vài hôm nay"];
const VI_WHO: &[&str] = &["khách hàng", "cả nhóm", "anh Minh", "chị Lan", "bộ phận kho", "đội kỹ thuật", "cửa hàng", "nhân viên giao hàng", "phòng kế toán", "quản lý chi nhánh", "người nhận", "bạn Hương"];
const VI_DOES: &[&str] = &[
    "kiểm tra lại đơn hàng trước khi giao", "gọi điện xác nhận địa chỉ", "họp bàn kế hoạch quý tới", "gửi báo cáo doanh thu qua email", "đề nghị giao hàng trong giờ hành chính", "đổi sang màu xanh dương",
    "nhận hàng tại quầy lễ tân", "cập nhật số lượng tồn kho", "yêu cầu xuất hóa đơn công ty", "thử tính năng mới trên điện thoại", "hẹn gặp đối tác ở quán cà phê gần văn phòng", "chuyển khoản phần tiền còn lại",
    "gói quà kèm thiệp chúc mừng", "phản hồi rất nhanh và nhiệt tình", "đặt thêm hai sản phẩm cùng loại", "sắp xếp lại kệ trưng bày", "ghi chú lại các yêu cầu đặc biệt", "bảo trì máy chủ trong một giờ",
    "đánh giá dịch vụ năm sao", "dời lịch hẹn sang tuần sau",
];

/// Products of the row, name and category together: (Vietnamese name, category, English name,
/// category).
const PRODUCTS: &[(&str, &str, &str, &str)] = &[
    ("Áo thun cotton", "Thời trang", "Cotton T-Shirt", "Clothing"),
    ("Quần jean nam", "Thời trang", "Men's Jeans", "Clothing"),
    ("Giày thể thao", "Thời trang", "Running Shoes", "Clothing"),
    ("Balo laptop", "Thời trang", "Laptop Backpack", "Clothing"),
    ("Tai nghe không dây", "Điện tử", "Wireless Headphones", "Electronics"),
    ("Bàn phím cơ", "Điện tử", "Mechanical Keyboard", "Electronics"),
    ("Chuột không dây", "Điện tử", "Wireless Mouse", "Electronics"),
    ("Sạc dự phòng 10000 mAh", "Điện tử", "Power Bank 10000 mAh", "Electronics"),
    ("Bình giữ nhiệt", "Gia dụng", "Insulated Bottle", "Home"),
    ("Đèn bàn LED", "Gia dụng", "LED Desk Lamp", "Home"),
    ("Nồi chiên không dầu", "Gia dụng", "Air Fryer", "Home"),
    ("Ấm đun siêu tốc", "Gia dụng", "Electric Kettle", "Home"),
    ("Sổ tay bìa cứng", "Văn phòng phẩm", "Hardcover Notebook", "Stationery"),
    ("Bút gel xanh", "Văn phòng phẩm", "Blue Gel Pen", "Stationery"),
    ("Cà phê rang xay", "Thực phẩm", "Ground Coffee", "Food"),
    ("Mật ong hoa nhãn", "Thực phẩm", "Raw Honey", "Food"),
    ("Hạt điều rang muối", "Thực phẩm", "Roasted Cashews", "Food"),
    ("Kem chống nắng", "Mỹ phẩm", "Sunscreen", "Beauty"),
    ("Sữa rửa mặt", "Mỹ phẩm", "Face Wash", "Beauty"),
    ("Son dưỡng môi", "Mỹ phẩm", "Lip Balm", "Beauty"),
];

/// US area codes for the en-US locale; the numbers use 555-0100…0199, kept for fiction.
const US_AREAS: &[&str] = &["212", "206", "303", "312", "404", "415", "512", "617", "702", "720", "808", "917"];
const US_STREETS: &[&str] = &["Main", "Oak", "Maple", "Cedar", "Elm", "Pine", "Washington", "Lake", "Hill", "Park", "Sunset", "Lincoln", "River", "Highland"];
const US_SUFFIXES: &[&str] = &["St", "Ave", "Rd", "Blvd", "Ln", "Dr", "Way", "Ct"];
/// City, state and the first three digits of its ZIP codes.
const US_PLACES: &[(&str, &str, &str)] = &[
    ("Springfield", "IL", "627"),
    ("Austin", "TX", "787"),
    ("Seattle", "WA", "981"),
    ("Denver", "CO", "802"),
    ("Portland", "OR", "972"),
    ("Boston", "MA", "021"),
    ("Columbus", "OH", "432"),
    ("San Diego", "CA", "921"),
    ("Atlanta", "GA", "303"),
    ("Madison", "WI", "537"),
];
const US_CO_NAMES: &[&str] = &["Northwind", "Contoso", "Fabrikam", "Blue Ridge", "Silver Lake", "Redwood", "Summit", "Harbor", "Pinecrest", "Lakeside", "Evergreen", "Granite"];
const US_CO_FIELDS: &[&str] = &["Software", "Logistics", "Foods", "Consulting", "Media", "Health", "Energy", "Design", "Systems", "Supply"];
const US_CO_KINDS: &[&str] = &["Inc.", "LLC", "Corp.", "Group", "Co."];

const URL_SECTIONS: &[&str] = &["san-pham", "tin-tuc", "blog", "danh-muc", "products", "docs", "users", "orders", "help", "events"];

// ======================================================================================
// Columns
// ======================================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    NameVi,
    NameEn,
    Email,
    PhoneVn,
    AddressVn,
    Company,
    Uuid,
    Int,
    Decimal,
    Bool,
    Date,
    DateTime,
    Enum,
    Lorem,
    LoremVi,
    Ip,
    Url,
    Color,
    Seq,
    /// A character pattern: # digit, @ lower case letter, ^ upper case letter, * letter or digit.
    Pattern,
    /// The row's person's gender (matches the names).
    Gender,
    /// A login name from the row's person ("an.nguyen").
    Username,
    /// Text made of other columns of the same row: "{first_name}.{last_name}", "{#}" the row number.
    Template,
    /// A product of a shop, or its category: columns of both in a row match.
    Product,
}

impl Kind {
    /// The type picker's groups, in order.
    pub const GROUPS: &'static [(&'static str, &'static [Kind])] = &[
        ("Người & liên hệ", &[Kind::NameVi, Kind::NameEn, Kind::Gender, Kind::Username, Kind::Email, Kind::PhoneVn, Kind::AddressVn, Kind::Company, Kind::Product]),
        ("Số", &[Kind::Seq, Kind::Int, Kind::Decimal, Kind::Bool]),
        ("Thời gian", &[Kind::Date, Kind::DateTime]),
        ("Văn bản", &[Kind::Enum, Kind::Pattern, Kind::Template, Kind::Lorem, Kind::LoremVi]),
        ("Kỹ thuật", &[Kind::Uuid, Kind::Ip, Kind::Url, Kind::Color]),
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::NameVi => t("Họ tên (Việt)"),
            Kind::NameEn => t("Tên (Anh)"),
            Kind::Email => "Email",
            Kind::PhoneVn => t("Số điện thoại VN"),
            Kind::AddressVn => t("Địa chỉ VN"),
            Kind::Company => t("Công ty"),
            Kind::Uuid => "UUID",
            Kind::Int => t("Số nguyên"),
            Kind::Decimal => t("Số thập phân"),
            Kind::Bool => t("Đúng / sai"),
            Kind::Date => t("Ngày"),
            Kind::DateTime => t("Ngày giờ"),
            Kind::Enum => t("Danh sách giá trị"),
            Kind::Lorem => t("Câu lorem"),
            Kind::LoremVi => t("Câu tiếng Việt"),
            Kind::Ip => t("Địa chỉ IP"),
            Kind::Url => "URL",
            Kind::Color => t("Màu hex"),
            Kind::Seq => t("Số thứ tự"),
            Kind::Pattern => t("Mẫu ký tự"),
            Kind::Gender => t("Giới tính"),
            Kind::Username => t("Tên đăng nhập"),
            Kind::Template => t("Ghép từ cột"),
            Kind::Product => t("Sản phẩm / danh mục"),
        }
    }
}

/// Where the people, phones, addresses and companies are from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Locale {
    #[default]
    Vi,
    /// en-US: 555-01xx phone numbers, US cities and ZIP codes.
    En,
}

impl Kind {
    /// The label in the type picker for the data locale.
    pub fn label_in(self, loc: Locale) -> &'static str {
        match (self, loc) {
            (Kind::PhoneVn, Locale::En) => t("Số điện thoại (Mỹ)"),
            (Kind::AddressVn, Locale::En) => t("Địa chỉ (Mỹ)"),
            _ => self.label(),
        }
    }
}

/// One column. The meaning of `min`, `max`, `decimals`, `list`, `option` and `unique` depends on
/// the kind (see `compile_kind`); unused fields are ignored.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Column {
    pub name: String,
    pub kind: Kind,
    pub min: String,
    pub max: String,
    pub decimals: u8,
    pub list: String,
    pub option: u8,
    pub unique: bool,
    /// Percent of cells left empty (null).
    pub nulls: u8,
    /// Whole and decimal numbers: only multiples of this ("1000" for prices in đồng); blank: any.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub step: String,
}

impl Default for Column {
    fn default() -> Self {
        Column::new("", Kind::NameVi)
    }
}

impl Column {
    /// A column of `kind` with that kind's default parameters.
    pub fn new(name: &str, kind: Kind) -> Self {
        let mut c = Column { name: name.to_string(), kind, min: String::new(), max: String::new(), decimals: 0, list: String::new(), option: 0, unique: false, nulls: 0, step: String::new() };
        c.reset_params();
        c
    }

    /// Puts the parameters back to the defaults of the column's kind (after a type change).
    pub fn reset_params(&mut self) {
        let (min, max, decimals, list, option) = match self.kind {
            Kind::Int => ("1", "1000", 0, "", 0),
            Kind::Decimal => ("0", "1000", 2, "", 0),
            Kind::Seq => ("1", "1", 0, "", 0),
            Kind::Date => ("2020-01-01", "2025-12-31", 0, "", 0),
            Kind::DateTime => ("2024-01-01 00:00", "2025-12-31 23:59", 0, "", 0),
            Kind::Bool => ("", "", 0, "", 50),
            Kind::Lorem | Kind::LoremVi => ("", "", 0, "", 1),
            Kind::Enum => ("", "", 0, "active, inactive, pending", 0),
            Kind::Pattern => ("", "", 0, "ORD-####-^^", 0),
            Kind::Template => ("", "", 0, "{#}", 0),
            _ => ("", "", 0, "", 0),
        };
        self.min = min.into();
        self.max = max.into();
        self.decimals = decimals;
        self.list = list.into();
        self.option = option;
        self.unique = false;
        self.step.clear();
    }

    fn with(mut self, f: impl FnOnce(&mut Column)) -> Self {
        f(&mut self);
        self
    }
}

/// A column turned into a generator, its parameters checked.
#[derive(Clone, Debug, PartialEq)]
pub enum Gen {
    /// 0 full name, 1 given name, 2 surname.
    NameVi(u8),
    /// 0 full name, 1 first, 2 last.
    NameEn(u8),
    /// Domain: 0 example.com, 1 example.org, 2 either.
    Email { domain: u8, unique: bool },
    /// 0 0912345678, 1 0912 345 678, 2 +84 912 345 678.
    Phone(u8),
    /// 0 full, 1 house number and street, 2 ward, 3 district, 4 province.
    Address(u8),
    Company,
    /// en-US: 0 (212) 555-0147, 1 212-555-0147, 2 +1 212 555 0147.
    PhoneUs(u8),
    /// en-US: 0 full, 1 number and street, 2 city, 3 state, 4 ZIP code.
    AddressUs(u8),
    CompanyUs,
    Uuid,
    Int(i64, i64),
    /// Scaled bounds (value × 10^decimals) and the decimals.
    Decimal(i64, i64, u8),
    /// Whole (dec None) or decimal numbers that are k × step, k from lo to hi; step is scaled like
    /// Decimal's bounds.
    Multiple { lo: i64, hi: i64, step: i64, dec: Option<u8> },
    /// en-US names, and 0 the product or 1 its category.
    Product { en: bool, part: u8 },
    /// Chance of true, in percent.
    Bool(u8),
    /// Days from the common era.
    Date(i32, i32),
    /// Unix seconds, and how to write them: 0 "2024-05-01 13:45:00", 1 ISO 8601 (a "T" between
    /// date and time), 2 Unix seconds, 3 Unix milliseconds (the last two as numbers).
    DateTime(i64, i64, u8),
    Enum(Vec<String>, bool),
    Lorem(u8),
    LoremVi(u8),
    /// 0 IPv4, 1 private IPv4, 2 IPv6 (documentation range 2001:db8::/32).
    Ip(u8),
    Url,
    Color(bool),
    Seq(i64, i64),
    Pattern(Vec<char>),
    /// 0 Nam / Nữ, 1 male / female, 2 M / F.
    Gender(u8),
    /// Ends with the row number when unique.
    Username { unique: bool },
    /// Text and the values of other columns of the row (see `parse_template`).
    Template(Vec<TPart>),
}

/// A piece of a template column.
#[derive(Clone, Debug, PartialEq)]
pub enum TPart {
    Lit(String),
    /// The row number, from 1.
    Row,
    /// A column by name, before `compile_in` finds it.
    Name(String),
    /// The value of column n of the same row.
    Col(usize),
}

/// Column names compare without case, Vietnamese letters included ("Tên" is "TÊN").
pub fn same_name(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    a.eq_ignore_ascii_case(b) || a.to_lowercase() == b.to_lowercase()
}

/// Splits a template: "{name}" is a column of the row, "{#}" the row number, "{{" and "}}" a
/// brace; anything else is kept as it is.
pub fn parse_template(s: &str) -> Result<Vec<TPart>, String> {
    let mut parts = Vec::new();
    let mut lit = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '{' if it.peek() == Some(&'{') => {
                it.next();
                lit.push('{');
            }
            '}' if it.peek() == Some(&'}') => {
                it.next();
                lit.push('}');
            }
            '{' => {
                let mut name = String::new();
                let mut closed = false;
                for d in it.by_ref() {
                    if d == '}' {
                        closed = true;
                        break;
                    }
                    name.push(d);
                }
                if !closed {
                    return Err(t("Thiếu dấu } trong mẫu ghép").to_string());
                }
                let name = name.trim();
                if name.is_empty() {
                    return Err(t("Thiếu tên cột trong {}").to_string());
                }
                if !lit.is_empty() {
                    parts.push(TPart::Lit(std::mem::take(&mut lit)));
                }
                parts.push(if name == "#" { TPart::Row } else { TPart::Name(name.to_string()) });
            }
            c => lit.push(c),
        }
    }
    if !lit.is_empty() {
        parts.push(TPart::Lit(lit));
    }
    Ok(parts)
}

/// Finds the columns a template of column `me` names. Other templates are filled in column
/// order, so only those before it can be used.
fn resolve_template(parts: Vec<TPart>, cols: &[Column], me: usize) -> Result<Vec<TPart>, String> {
    parts
        .into_iter()
        .map(|p| match p {
            TPart::Name(n) => match cols.iter().position(|c| same_name(&c.name, &n)) {
                None => Err(tf(format!("Không có cột \"{}\"", n))),
                Some(j) if cols[j].kind == Kind::Template && j >= me => Err(tf(format!("Không dùng được cột \"{}\": chỉ ghép được cột ghép đứng trước", n))),
                Some(j) => Ok(TPart::Col(j)),
            },
            p => Ok(p),
        })
        .collect()
}

/// A template's value stops growing here (bytes): templates that repeat other templates multiply
/// in length, and a short chain of them could fill the memory.
const TEMPLATE_MAX: usize = 16 * 1024;

/// Fills a template from the row's values (missing or null ones are empty).
fn render_template(parts: &[TPart], vals: &[Val], row: u64) -> String {
    let mut out = String::new();
    for p in parts {
        if out.len() >= TEMPLATE_MAX {
            break;
        }
        match p {
            TPart::Lit(s) => out.push_str(s),
            TPart::Row => out.push_str(&(row + 1).to_string()),
            TPart::Col(j) => out.push_str(&vals.get(*j).and_then(Val::text).unwrap_or_default()),
            TPart::Name(_) => {}
        }
    }
    out
}

impl Gen {
    /// Whether the values are numbers (right-aligned in the preview and in Markdown).
    pub fn numeric(&self) -> bool {
        matches!(self, Gen::Int(..) | Gen::Decimal(..) | Gen::Multiple { .. } | Gen::Seq(..) | Gen::Enum(_, true) | Gen::DateTime(_, _, 2 | 3))
    }
}

/// Parses a decimal number into units of 10^-decimals ("12.5" with 2 decimals is 1250).
pub fn parse_scaled(s: &str, decimals: u8) -> Option<i64> {
    let s = s.trim().replace(',', ".");
    let f: f64 = s.parse().ok()?;
    let v = (f * 10f64.powi(decimals as i32)).round();
    if !v.is_finite() || v.abs() > 9.0e15 {
        return None;
    }
    Some(v as i64)
}

fn parse_date(s: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

/// "YYYY-MM-DD", "YYYY-MM-DD HH:MM" or "YYYY-MM-DD HH:MM:SS" (or with a "T") as Unix seconds; a
/// date alone (or a minute) is its start, or its end when `end` is set.
pub fn parse_datetime(s: &str, end: bool) -> Option<i64> {
    let s = s.trim().replace('T', " ");
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S") {
        return Some(dt.and_utc().timestamp());
    }
    // A minute as "to" runs to its last second, as a date runs to the end of its day.
    if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M") {
        return Some(dt.and_utc().timestamp() + if end { 59 } else { 0 });
    }
    let d = parse_date(&s)?;
    let dt = if end { d.and_hms_opt(23, 59, 59)? } else { d.and_hms_opt(0, 0, 0)? };
    Some(dt.and_utc().timestamp())
}

/// The k with lo <= k × step <= hi, as a range; None when there is none. `step` is positive.
fn multiples(lo: i64, hi: i64, step: i64) -> Option<(i64, i64)> {
    let first = lo.div_euclid(step) + i64::from(lo.rem_euclid(step) != 0);
    let last = hi.div_euclid(step);
    (first <= last).then_some((first, last))
}

/// The numbers lo..=hi, or their multiples of the column's step when it has one.
fn stepped(c: &Column, lo: i64, hi: i64, dec: Option<u8>) -> Result<Gen, String> {
    if c.step.trim().is_empty() {
        return Ok(dec.map_or(Gen::Int(lo, hi), |d| Gen::Decimal(lo, hi, d)));
    }
    let step = match dec {
        None => c.step.trim().parse().ok(),
        Some(d) => parse_scaled(&c.step, d),
    };
    let step = step.filter(|s| *s > 0).ok_or_else(|| t("Bội số phải lớn hơn 0").to_string())?;
    // "0.015" with 2 decimals would quietly become 0.02.
    if let (Some(d), Some(fine)) = (dec, parse_scaled(&c.step, 6)) {
        if step.checked_mul(10i64.pow(6 - u32::from(d.min(6)))) != Some(fine) {
            return Err(t("Bội số có nhiều chữ số thập phân hơn cột").to_string());
        }
    }
    let (lo, hi) = multiples(lo, hi, step).ok_or_else(|| tf(format!("Không có bội số nào của {} trong khoảng này", c.step.trim())))?;
    Ok(Gen::Multiple { lo, hi, step, dec })
}

/// The items of an enum list: split on commas and new lines, trimmed, empty ones dropped.
pub fn enum_items(list: &str) -> Vec<String> {
    list.split([',', '\n']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// Checks one column's parameters and builds its generator. The error is for the user.
pub fn compile_kind(c: &Column) -> Result<Gen, String> {
    compile_kind_in(c, Locale::Vi)
}

/// compile_kind for a data locale: phones, addresses and companies follow it.
pub fn compile_kind_in(c: &Column, loc: Locale) -> Result<Gen, String> {
    let en = loc == Locale::En;
    let range = |lo: Option<i64>, hi: Option<i64>| -> Result<(i64, i64), String> {
        let lo = lo.ok_or_else(|| t("Giá trị \"từ\" không hợp lệ").to_string())?;
        let hi = hi.ok_or_else(|| t("Giá trị \"đến\" không hợp lệ").to_string())?;
        if lo > hi {
            return Err(t("\"Từ\" lớn hơn \"đến\"").to_string());
        }
        Ok((lo, hi))
    };
    Ok(match c.kind {
        Kind::NameVi => Gen::NameVi(c.option.min(2)),
        Kind::NameEn => Gen::NameEn(c.option.min(2)),
        Kind::Email => Gen::Email { domain: c.option.min(2), unique: c.unique },
        Kind::PhoneVn if en => Gen::PhoneUs(c.option.min(2)),
        Kind::AddressVn if en => Gen::AddressUs(c.option.min(4)),
        Kind::Company if en => Gen::CompanyUs,
        Kind::PhoneVn => Gen::Phone(c.option.min(2)),
        Kind::AddressVn => Gen::Address(c.option.min(4)),
        Kind::Company => Gen::Company,
        Kind::Uuid => Gen::Uuid,
        Kind::Gender => Gen::Gender(c.option.min(2)),
        Kind::Username => Gen::Username { unique: c.unique },
        Kind::Int => {
            let (lo, hi) = range(c.min.trim().parse().ok(), c.max.trim().parse().ok())?;
            stepped(c, lo, hi, None)?
        }
        Kind::Decimal => {
            let d = c.decimals.min(6);
            let (lo, hi) = range(parse_scaled(&c.min, d), parse_scaled(&c.max, d))?;
            stepped(c, lo, hi, Some(d))?
        }
        Kind::Product => Gen::Product { en, part: c.option.min(1) },
        Kind::Seq => {
            let start = c.min.trim().parse().map_err(|_| t("Số bắt đầu không hợp lệ").to_string())?;
            let step = c.max.trim().parse().map_err(|_| t("Bước không hợp lệ").to_string())?;
            Gen::Seq(start, step)
        }
        Kind::Bool => Gen::Bool(c.option.min(100)),
        Kind::Date => {
            use chrono::Datelike;
            let bad = || t("Ngày không hợp lệ (YYYY-MM-DD)").to_string();
            let lo = parse_date(&c.min).ok_or_else(bad)?.num_days_from_ce();
            let hi = parse_date(&c.max).ok_or_else(bad)?.num_days_from_ce();
            let (lo, hi) = range(Some(lo as i64), Some(hi as i64))?;
            Gen::Date(lo as i32, hi as i32)
        }
        Kind::DateTime => {
            let bad = || t("Thời điểm không hợp lệ (YYYY-MM-DD HH:MM)").to_string();
            let lo = parse_datetime(&c.min, false).ok_or_else(bad)?;
            let hi = parse_datetime(&c.max, true).ok_or_else(bad)?;
            let (lo, hi) = range(Some(lo), Some(hi))?;
            Gen::DateTime(lo, hi, c.option.min(3))
        }
        Kind::Enum => {
            let items = enum_items(&c.list);
            if items.is_empty() {
                return Err(t("Danh sách giá trị trống").to_string());
            }
            // All whole numbers written plainly: numbers, not text. "007" or "+5" stay text, or
            // their zeros and signs would be lost.
            let numeric = items.iter().all(|s| s.parse::<i64>().is_ok_and(|n| n.to_string() == *s));
            Gen::Enum(items, numeric)
        }
        Kind::Lorem => Gen::Lorem(c.option.clamp(1, 5)),
        Kind::LoremVi => Gen::LoremVi(c.option.clamp(1, 5)),
        Kind::Ip => Gen::Ip(c.option.min(2)),
        Kind::Url => Gen::Url,
        Kind::Color => Gen::Color(c.unique),
        Kind::Pattern => {
            if c.list.is_empty() {
                return Err(t("Mẫu ký tự trống").to_string());
            }
            if c.list.chars().count() > 500 {
                return Err(t("Mẫu ký tự quá dài (tối đa 500)").to_string());
            }
            Gen::Pattern(c.list.chars().collect())
        }
        Kind::Template => {
            if c.list.trim().is_empty() {
                return Err(t("Mẫu ghép trống").to_string());
            }
            if c.list.chars().count() > 500 {
                return Err(t("Mẫu ghép quá dài (tối đa 500)").to_string());
            }
            Gen::Template(parse_template(&c.list)?)
        }
    })
}

/// The columns, ready to generate.
#[derive(Clone, Debug)]
pub struct Spec {
    pub names: Vec<String>,
    pub kinds: Vec<Kind>,
    pub gens: Vec<Gen>,
    pub nulls: Vec<u8>,
    /// Emails are made from the English name (the first name column is English).
    pub email_en: bool,
}

/// Checks every column. On failure: (column index, message) for each problem.
pub fn compile(cols: &[Column]) -> Result<Spec, Vec<(usize, String)>> {
    compile_in(cols, Locale::Vi)
}

/// compile for a data locale.
pub fn compile_in(cols: &[Column], loc: Locale) -> Result<Spec, Vec<(usize, String)>> {
    let mut errs = Vec::new();
    let mut gens = Vec::new();
    // Names compare like `same_name`; a set, as this runs every frame and a pasted table is long.
    let mut seen = std::collections::HashSet::new();
    for (i, c) in cols.iter().enumerate() {
        let name = c.name.trim();
        if name.is_empty() {
            errs.push((i, t("Tên cột trống").to_string()));
        } else if !seen.insert(name.to_lowercase()) {
            errs.push((i, t("Tên cột bị trùng").to_string()));
        }
        match compile_kind_in(c, loc).and_then(|g| match g {
            Gen::Template(parts) => resolve_template(parts, cols, i).map(Gen::Template),
            g => Ok(g),
        }) {
            Ok(g) => gens.push(g),
            Err(e) => errs.push((i, e)),
        }
    }
    if cols.is_empty() {
        errs.push((0, t("Chưa có cột nào").to_string()));
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let email_en = cols.iter().find(|c| matches!(c.kind, Kind::NameVi | Kind::NameEn)).is_some_and(|c| c.kind == Kind::NameEn);
    Ok(Spec {
        names: cols.iter().map(|c| c.name.trim().to_string()).collect(),
        kinds: cols.iter().map(|c| c.kind).collect(),
        gens,
        nulls: cols.iter().map(|c| c.nulls.min(100)).collect(),
        email_en,
    })
}

// ======================================================================================
// Values
// ======================================================================================

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Null,
    Int(i64),
    /// value × 10^decimals, decimals.
    Num(i64, u8),
    Bool(bool),
    Str(String),
}

/// A scaled decimal as text, exactly ("1250", 2 → "12.50").
pub fn fmt_scaled(n: i64, d: u8) -> String {
    if d == 0 {
        return n.to_string();
    }
    let pow = 10u64.pow(d as u32);
    let a = n.unsigned_abs();
    format!("{}{}.{:0w$}", if n < 0 { "-" } else { "" }, a / pow, a % pow, w = d as usize)
}

impl Val {
    /// The value as plain text; None for null.
    pub fn text(&self) -> Option<String> {
        match self {
            Val::Null => None,
            Val::Int(n) => Some(n.to_string()),
            Val::Num(n, d) => Some(fmt_scaled(*n, *d)),
            Val::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
            Val::Str(s) => Some(s.clone()),
        }
    }
}

/// The person behind a row: every name and email column of the row uses the same one.
#[derive(Clone, Debug)]
pub struct Person {
    pub male: bool,
    pub sur: &'static str,
    pub mid: &'static str,
    pub given: &'static str,
    pub en_first: &'static str,
    pub en_last: &'static str,
    /// What the row sells: an index into `PRODUCTS`.
    pub product: usize,
}

fn person(rng: &mut Rng) -> Person {
    let male = rng.below(2) == 0;
    Person {
        male,
        sur: rng.pick(VI_SURNAMES),
        mid: rng.pick(if male { VI_MID_MALE } else { VI_MID_FEMALE }),
        given: rng.pick(if male { VI_GIVEN_MALE } else { VI_GIVEN_FEMALE }),
        en_first: rng.pick(if male { EN_FIRST_MALE } else { EN_FIRST_FEMALE }),
        en_last: rng.pick(EN_LAST),
        // Last, so the names of a seed stay what they were.
        product: rng.below(PRODUCTS.len() as u64) as usize,
    }
}

/// Lower case ASCII without Vietnamese marks ("Đặng" → "dang"), for emails and URLs.
pub fn ascii_fold(s: &str) -> String {
    s.chars()
        .filter_map(|c| {
            let c = c.to_lowercase().next().unwrap_or(c);
            let f = match c {
                'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ' | 'ẩ' | 'ẫ' | 'ậ' => 'a',
                'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' => 'e',
                'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' => 'i',
                'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ' | 'ở' | 'ỡ' | 'ợ' => 'o',
                'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' => 'u',
                'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' => 'y',
                'đ' => 'd',
                c => c,
            };
            f.is_ascii_alphanumeric().then_some(f)
        })
        .collect()
}

fn email_of(p: &Person, en: bool, rng: &mut Rng, domain: u8, unique: Option<u64>) -> String {
    let (first, last, mid) = if en { (ascii_fold(p.en_first), ascii_fold(p.en_last), String::new()) } else { (ascii_fold(p.given), ascii_fold(p.sur), ascii_fold(p.mid)) };
    let initials = |s: &str| s.chars().next().map(String::from).unwrap_or_default();
    // A unique email ends with the row number, so it never needs random digits of its own.
    let n = rng.below(if unique.is_some() { 4 } else { 5 });
    let mut local = match n {
        0 => format!("{first}.{last}"),
        1 => format!("{first}{last}"),
        2 if en => format!("{}.{last}", initials(&first)),
        2 => format!("{last}.{first}"),
        3 if en => format!("{first}_{last}"),
        3 => format!("{first}{}{}", initials(&last), initials(&mid)),
        _ => format!("{first}.{last}{}", rng.range(1, 99)),
    };
    if let Some(row) = unique {
        local.push_str(&(row + 1).to_string());
    }
    let dom = match domain {
        0 => "example.com",
        1 => "example.org",
        _ => *rng.pick(&["example.com", "example.org"]),
    };
    format!("{local}@{dom}")
}

/// A login name from the row's person: ascii, lower case, made of the name; with `unique` it
/// ends with the row number (every other part ends with a letter, so rows never collide).
fn username_of(p: &Person, en: bool, rng: &mut Rng, unique: Option<u64>) -> String {
    let (first, last) = if en { (ascii_fold(p.en_first), ascii_fold(p.en_last)) } else { (ascii_fold(p.given), ascii_fold(p.sur)) };
    let initial = last.chars().next().map(String::from).unwrap_or_default();
    let mut u = match rng.below(if unique.is_some() { 3 } else { 4 }) {
        0 => format!("{first}.{last}"),
        1 => format!("{first}_{last}"),
        2 => format!("{first}{initial}"),
        _ => format!("{first}{last}{}", rng.range(1, 999)),
    };
    if let Some(row) = unique {
        u.push_str(&(row + 1).to_string());
    }
    u
}

fn digits(rng: &mut Rng, n: usize) -> String {
    (0..n).map(|_| char::from(b'0' + rng.below(10) as u8)).collect()
}

fn phone(rng: &mut Rng, style: u8) -> String {
    let pre = rng.pick(VN_PREFIXES);
    let rest = digits(rng, 7);
    match style {
        1 => format!("{}{} {} {}", pre, &rest[..1], &rest[1..4], &rest[4..]),
        2 => format!("+84 {}{} {} {}", &pre[1..], &rest[..1], &rest[1..4], &rest[4..]),
        _ => format!("{pre}{rest}"),
    }
}

fn address(rng: &mut Rng, part: u8) -> String {
    let (prov, dists) = rng.pick(VN_PLACES);
    let (dist, wards) = rng.pick(dists);
    let ward = rng.pick(wards);
    let num = rng.range(1, 299);
    let house = if rng.chance(25) { format!("{}/{}", num, rng.range(1, 40)) } else { num.to_string() };
    let street = format!("{} {}", house, rng.pick(VN_STREETS));
    match part {
        1 => street,
        2 => ward.to_string(),
        3 => dist.to_string(),
        4 => prov.to_string(),
        _ => format!("{street}, {ward}, {dist}, {prov}"),
    }
}

fn phone_us(rng: &mut Rng, style: u8) -> String {
    let area = rng.pick(US_AREAS);
    let line = format!("01{}", digits(rng, 2));
    match style {
        1 => format!("{area}-555-{line}"),
        2 => format!("+1 {area} 555 {line}"),
        _ => format!("({area}) 555-{line}"),
    }
}

fn address_us(rng: &mut Rng, part: u8) -> String {
    let (city, state, zip3) = rng.pick(US_PLACES);
    let zip = format!("{zip3}{}", digits(rng, 2));
    let mut street = format!("{} {} {}", rng.range(1, 9999), rng.pick(US_STREETS), rng.pick(US_SUFFIXES));
    if rng.chance(20) {
        street.push_str(&format!(", Apt {}", rng.range(1, 40)));
    }
    match part {
        1 => street,
        2 => city.to_string(),
        3 => state.to_string(),
        4 => zip,
        _ => format!("{street}, {city}, {state} {zip}"),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn sentences(rng: &mut Rng, words: &[&str], n: u8) -> String {
    let mut out = Vec::new();
    for _ in 0..n.max(1) {
        let len = rng.range(5, 12) as usize;
        let s: Vec<&str> = (0..len).map(|_| *rng.pick(words)).collect();
        out.push(format!("{}.", capitalize(&s.join(" "))));
    }
    out.join(" ")
}

/// `n` Vietnamese sentences; the time is left out of some, and always after the first.
fn sentences_vi(rng: &mut Rng, n: u8) -> String {
    let mut out = Vec::new();
    for i in 0..n.max(1) {
        let (time, who, does) = (rng.pick(VI_TIMES), rng.pick(VI_WHO), rng.pick(VI_DOES));
        out.push(if rng.chance(50) && i == 0 { format!("{time}, {who} {does}.") } else { format!("{} {does}.", capitalize(who)) });
    }
    out.join(" ")
}

fn uuid_v4(rng: &mut Rng) -> String {
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&rng.next_u64().to_le_bytes());
    b[8..].copy_from_slice(&rng.next_u64().to_le_bytes());
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn ip(rng: &mut Rng, kind: u8) -> String {
    match kind {
        1 => match rng.below(3) {
            0 => format!("10.{}.{}.{}", rng.below(256), rng.below(256), rng.range(1, 254)),
            1 => format!("172.{}.{}.{}", rng.range(16, 31), rng.below(256), rng.range(1, 254)),
            _ => format!("192.168.{}.{}", rng.below(256), rng.range(1, 254)),
        },
        2 => {
            let g: Vec<String> = (0..6).map(|_| format!("{:x}", rng.below(0x10000))).collect();
            format!("2001:db8:{}", g.join(":"))
        }
        _ => {
            // Public-looking: no 0, 10, 127, 169.254, 172.16/12, 192.168 or multicast.
            loop {
                let a = rng.range(1, 223);
                let b = rng.below(256) as i64;
                if a == 10 || a == 127 || (a == 169 && b == 254) || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) {
                    continue;
                }
                return format!("{}.{}.{}.{}", a, b, rng.below(256), rng.range(1, 254));
            }
        }
    }
}

fn url(rng: &mut Rng) -> String {
    let host = format!("{}example.{}", rng.pick(&["", "www.", "shop.", "blog.", "api."]), rng.pick(&["com", "org", "net"]));
    let n = rng.range(1, 3) as usize;
    let slug: Vec<&str> = (0..n).map(|_| *rng.pick(LOREM)).collect();
    let mut u = format!("https://{}/{}/{}", host, rng.pick(URL_SECTIONS), slug.join("-"));
    if rng.chance(30) {
        u.push_str(&format!("?id={}", rng.range(1, 9999)));
    }
    u
}

fn date_text(days: i32) -> String {
    chrono::NaiveDate::from_num_days_from_ce_opt(days).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

fn datetime_text(secs: i64, iso: bool) -> String {
    chrono::DateTime::from_timestamp(secs, 0).map(|d| d.naive_utc().format(if iso { "%Y-%m-%dT%H:%M:%S" } else { "%Y-%m-%d %H:%M:%S" }).to_string()).unwrap_or_default()
}

/// Fills a character pattern: # a digit, @ a lower case letter, ^ an upper case letter, * a
/// letter or digit; a backslash writes the next character as it is; anything else is kept.
pub fn pattern(rng: &mut Rng, pat: &[char]) -> String {
    const LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(pat.len());
    let mut it = pat.iter();
    while let Some(&c) = it.next() {
        match c {
            '#' => out.push(char::from(b'0' + rng.below(10) as u8)),
            '@' => out.push(char::from(*rng.pick(LOWER))),
            '^' => out.push(char::from(rng.pick(LOWER).to_ascii_uppercase())),
            '*' => out.push(char::from(*rng.pick(ALNUM))),
            '\\' => {
                if let Some(&n) = it.next() {
                    out.push(n);
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// One cell. `rng` is the cell's own stream; `person` the row's person.
pub fn gen_value(g: &Gen, rng: &mut Rng, row: u64, p: &Person, email_en: bool) -> Val {
    match g {
        Gen::NameVi(0) => Val::Str(format!("{} {} {}", p.sur, p.mid, p.given)),
        Gen::NameVi(1) => Val::Str(p.given.to_string()),
        Gen::NameVi(_) => Val::Str(p.sur.to_string()),
        Gen::NameEn(0) => Val::Str(format!("{} {}", p.en_first, p.en_last)),
        Gen::NameEn(1) => Val::Str(p.en_first.to_string()),
        Gen::NameEn(_) => Val::Str(p.en_last.to_string()),
        Gen::Email { domain, unique } => Val::Str(email_of(p, email_en, rng, *domain, unique.then_some(row))),
        Gen::Phone(s) => Val::Str(phone(rng, *s)),
        Gen::Address(part) => Val::Str(address(rng, *part)),
        Gen::Company => Val::Str(format!("{} {} {}", rng.pick(CO_KINDS), rng.pick(CO_FIELDS), rng.pick(CO_NAMES))),
        Gen::PhoneUs(s) => Val::Str(phone_us(rng, *s)),
        Gen::AddressUs(part) => Val::Str(address_us(rng, *part)),
        Gen::CompanyUs => Val::Str(format!("{} {} {}", rng.pick(US_CO_NAMES), rng.pick(US_CO_FIELDS), rng.pick(US_CO_KINDS))),
        Gen::Uuid => Val::Str(uuid_v4(rng)),
        Gen::Int(lo, hi) => Val::Int(rng.range(*lo, *hi)),
        Gen::Decimal(lo, hi, d) => Val::Num(rng.range(*lo, *hi), *d),
        Gen::Multiple { lo, hi, step, dec } => {
            let n = rng.range(*lo, *hi).saturating_mul(*step);
            dec.map_or(Val::Int(n), |d| Val::Num(n, d))
        }
        Gen::Product { en, part } => {
            let (name, cat, name_en, cat_en) = PRODUCTS[p.product % PRODUCTS.len()];
            Val::Str(match (en, part) { (false, 0) => name, (false, _) => cat, (true, 0) => name_en, (true, _) => cat_en }.to_string())
        }
        Gen::Bool(pct) => Val::Bool(rng.chance(*pct)),
        Gen::Date(lo, hi) => Val::Str(date_text(rng.range(*lo as i64, *hi as i64) as i32)),
        Gen::DateTime(lo, hi, style) => {
            let secs = rng.range(*lo, *hi);
            match *style {
                2 => Val::Int(secs),
                // The milliseconds come after the seconds in the stream: the same instant as style 2.
                3 => Val::Int(secs.saturating_mul(1000).saturating_add(rng.below(1000) as i64)),
                _ => Val::Str(datetime_text(secs, *style == 1)),
            }
        }
        Gen::Enum(items, numeric) => {
            let s = rng.pick(items);
            match s.parse::<i64>() {
                Ok(n) if *numeric => Val::Int(n),
                _ => Val::Str(s.clone()),
            }
        }
        Gen::Lorem(n) => Val::Str(sentences(rng, LOREM, *n)),
        Gen::LoremVi(n) => Val::Str(sentences_vi(rng, *n)),
        Gen::Ip(k) => Val::Str(ip(rng, *k)),
        Gen::Url => Val::Str(url(rng)),
        Gen::Color(upper) => {
            let s = format!("#{:06x}", rng.below(0x100_0000));
            Val::Str(if *upper { s.to_uppercase() } else { s })
        }
        Gen::Pattern(pat) => Val::Str(pattern(rng, pat)),
        Gen::Gender(style) => Val::Str(
            match (*style, p.male) {
                (1, true) => "male",
                (1, false) => "female",
                (2, true) => "M",
                (2, false) => "F",
                (_, true) => "Nam",
                (_, false) => "Nữ",
            }
            .to_string(),
        ),
        Gen::Username { unique } => Val::Str(username_of(p, email_en, rng, unique.then_some(row))),
        // Alone, without the row: only the text and the row number (`row_values` fills the rest).
        Gen::Template(parts) => Val::Str(render_template(parts, &[], row)),
        Gen::Seq(start, step) => Val::Int((*start as i128 + row as i128 * *step as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64),
    }
}

/// The values of row `row` (0-based).
pub fn row_values(spec: &Spec, seed: u64, row: u64) -> Vec<Val> {
    let mut pr = Rng::new(lane_seed(seed, row, u64::MAX));
    let who = person(&mut pr);
    let is_null = |i: usize| spec.nulls[i] > 0 && Rng::new(lane_seed(seed, row, 0x4E55_4C4C_0000 + i as u64)).chance(spec.nulls[i]);
    let mut vals: Vec<Val> = spec
        .gens
        .iter()
        .enumerate()
        .map(|(i, g)| {
            // Templates come after, once the values they use are there.
            if is_null(i) || matches!(g, Gen::Template(_)) {
                return Val::Null;
            }
            let mut rng = Rng::new(lane_seed(seed, row, i as u64));
            gen_value(g, &mut rng, row, &who, spec.email_en)
        })
        .collect();
    for (i, g) in spec.gens.iter().enumerate() {
        if let Gen::Template(parts) = g {
            if !is_null(i) {
                vals[i] = Val::Str(render_template(parts, &vals, row));
            }
        }
    }
    vals
}

// ======================================================================================
// Output formats
// ======================================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    #[default]
    Json,
    Ndjson,
    Csv,
    Sql,
    Markdown,
}

impl Format {
    pub fn ext(self) -> &'static str {
        match self {
            Format::Json => "json",
            Format::Ndjson => "ndjson",
            Format::Csv => "csv",
            Format::Sql => "sql",
            Format::Markdown => "md",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dialect {
    #[default]
    MySql,
    Postgres,
    Sqlite,
    SqlServer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delim {
    #[default]
    Comma,
    Semicolon,
    Tab,
}

impl Delim {
    fn ch(self) -> char {
        match self {
            Delim::Comma => ',',
            Delim::Semicolon => ';',
            Delim::Tab => '\t',
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutOpts {
    pub format: Format,
    pub table: String,
    pub dialect: Dialect,
    pub create_table: bool,
    pub delim: Delim,
    /// A UTF-8 byte order mark at the start of a saved CSV file, so Excel reads Vietnamese right.
    pub bom: bool,
}

impl Default for OutOpts {
    fn default() -> Self {
        OutOpts { format: Format::Json, table: "users".into(), dialect: Dialect::MySql, create_table: false, delim: Delim::Comma, bom: true }
    }
}

impl OutOpts {
    /// The SQL table name, "data" when left blank (the field may be emptied while typing).
    pub fn table_name(&self) -> &str {
        match self.table.trim() {
            "" => "data",
            name => name,
        }
    }
}

/// Rows per INSERT statement.
const SQL_BATCH: usize = 100;

fn json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn json_val(v: &Val, out: &mut String) {
    match v {
        Val::Null => out.push_str("null"),
        Val::Str(s) => json_str(s, out),
        other => out.push_str(&other.text().unwrap_or_default()),
    }
}

fn json_obj(names: &[String], vals: &[Val], out: &mut String) {
    out.push('{');
    for (i, (n, v)) in names.iter().zip(vals).enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        json_str(n, out);
        out.push_str(": ");
        json_val(v, out);
    }
    out.push('}');
}

/// A CSV field, quoted when it holds the delimiter, a quote, a line break or edge spaces.
pub fn csv_field(s: &str, delim: char, out: &mut String) {
    let needs = s.contains(delim) || s.contains('"') || s.contains('\n') || s.contains('\r') || s.starts_with(' ') || s.ends_with(' ');
    if needs {
        out.push('"');
        out.push_str(&s.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(s);
    }
}

/// A table name quoted for the dialect; "schema.table" quotes each part. With an empty part
/// ("users." or ".") it is one name: an empty identifier is an error in every dialect.
pub fn sql_ident(name: &str, d: Dialect) -> String {
    if name.split('.').any(|part| part.trim().is_empty()) {
        return sql_col(name, d);
    }
    name.split('.').map(|part| sql_col(part.trim(), d)).collect::<Vec<_>>().join(".")
}

/// A column name quoted for the dialect, as one identifier: a dot is part of the name
/// ("user.name" is one column, not table "user" column "name").
pub fn sql_col(name: &str, d: Dialect) -> String {
    match d {
        Dialect::MySql => format!("`{}`", name.replace('`', "``")),
        Dialect::SqlServer => format!("[{}]", name.replace(']', "]]")),
        _ => format!("\"{}\"", name.replace('"', "\"\"")),
    }
}

/// A value as an SQL literal.
pub fn sql_lit(v: &Val, d: Dialect, out: &mut String) {
    match v {
        Val::Null => out.push_str("NULL"),
        Val::Bool(b) => out.push_str(match (d, b) {
            (Dialect::Sqlite | Dialect::SqlServer, true) => "1",
            (Dialect::Sqlite | Dialect::SqlServer, false) => "0",
            (_, true) => "TRUE",
            (_, false) => "FALSE",
        }),
        Val::Str(s) => {
            // Without the N, SQL Server turns the letters its code page lacks into "?".
            if d == Dialect::SqlServer && !s.is_ascii() {
                out.push('N');
            }
            out.push('\'');
            for c in s.chars() {
                match c {
                    '\'' => out.push_str("''"),
                    // MySQL reads a backslash as an escape unless NO_BACKSLASH_ESCAPES is on.
                    '\\' if d == Dialect::MySql => out.push_str("\\\\"),
                    c => out.push(c),
                }
            }
            out.push('\'');
        }
        other => out.push_str(&other.text().unwrap_or_default()),
    }
}

fn sql_type(k: Kind, g: &Gen, d: Dialect) -> String {
    let (my, pg, lite): (String, String, &str) = match g {
        Gen::Int(..) | Gen::Seq(..) | Gen::Multiple { dec: None, .. } => ("BIGINT".into(), "BIGINT".into(), "INTEGER"),
        Gen::Enum(_, true) => ("BIGINT".into(), "BIGINT".into(), "INTEGER"),
        Gen::Decimal(_, _, dec) | Gen::Multiple { dec: Some(dec), .. } => (format!("DECIMAL(20,{dec})"), format!("NUMERIC(20,{dec})"), "REAL"),
        Gen::Bool(_) => ("BOOLEAN".into(), "BOOLEAN".into(), "INTEGER"),
        Gen::Date(..) => ("DATE".into(), "DATE".into(), "TEXT"),
        Gen::DateTime(_, _, 2 | 3) => ("BIGINT".into(), "BIGINT".into(), "INTEGER"),
        Gen::DateTime(..) => ("DATETIME".into(), "TIMESTAMP".into(), "TEXT"),
        Gen::Uuid => ("CHAR(36)".into(), "UUID".into(), "TEXT"),
        Gen::Pattern(p) if p.len() > 255 => ("TEXT".into(), "TEXT".into(), "TEXT"),
        Gen::Enum(items, false) if items.iter().any(|s| s.chars().count() > 255) => ("TEXT".into(), "TEXT".into(), "TEXT"),
        _ if matches!(k, Kind::Lorem | Kind::LoremVi | Kind::Template) => ("TEXT".into(), "TEXT".into(), "TEXT"),
        _ => ("VARCHAR(255)".into(), "VARCHAR(255)".into(), "TEXT"),
    };
    match d {
        Dialect::MySql => my,
        Dialect::Postgres => pg,
        Dialect::Sqlite => lite.to_string(),
        Dialect::SqlServer => match my.as_str() {
            "BOOLEAN" => "BIT".into(),
            "DATETIME" => "DATETIME2".into(),
            "CHAR(36)" => "UNIQUEIDENTIFIER".into(),
            "TEXT" => "NVARCHAR(MAX)".into(),
            "VARCHAR(255)" => "NVARCHAR(255)".into(),
            _ => my,
        },
    }
}

fn create_table(spec: &Spec, o: &OutOpts, out: &mut String) {
    let table = sql_ident(o.table_name(), o.dialect);
    if o.dialect == Dialect::SqlServer {
        // It has no IF NOT EXISTS here.
        out.push_str(&format!("IF OBJECT_ID(N'{}', N'U') IS NULL\nCREATE TABLE {table} (\n", table.replace('\'', "''")));
    } else {
        out.push_str(&format!("CREATE TABLE IF NOT EXISTS {table} (\n"));
    }
    // A sequence with step 0 repeats its number: not a key.
    let pk = spec.gens.iter().position(|g| matches!(g, Gen::Seq(_, step) if *step != 0));
    for (i, n) in spec.names.iter().enumerate() {
        out.push_str(&format!("  {} {}", sql_col(n, o.dialect), sql_type(spec.kinds[i], &spec.gens[i], o.dialect)));
        if pk == Some(i) && spec.nulls[i] == 0 {
            out.push_str(" PRIMARY KEY");
        } else if spec.nulls[i] == 0 {
            out.push_str(" NOT NULL");
        }
        out.push_str(if i + 1 < spec.names.len() { ",\n" } else { "\n" });
    }
    out.push_str(");\n\n");
}

fn md_cell(s: &str) -> String {
    s.replace('\\', "\\\\").replace('|', "\\|").replace("\r\n", " ").replace(['\n', '\r'], " ")
}

/// Rows shown in the preview table.
pub const PREVIEW_ROWS: usize = 50;
/// Lines shown in the text view.
pub const TEXT_LINES: usize = 300;
pub const MAX_ROWS: u32 = 100_000;

#[derive(Debug)]
pub struct Generated {
    pub text: String,
    pub headers: Vec<String>,
    pub numeric: Vec<bool>,
    pub preview: Vec<Vec<Option<String>>>,
    /// The first `TEXT_LINES` lines of `text`, and how many lines there are in all.
    pub head: String,
    pub lines: usize,
    pub rows: usize,
    pub seed: u64,
    pub format: Format,
    pub millis: u128,
}

/// The biggest result made: running out of memory ends the whole app, and Copy and Save may each
/// need another copy of it.
pub const MAX_OUT: usize = 512 << 20;

/// Why a run ended without a result.
#[derive(Debug, PartialEq)]
pub enum Stop {
    Cancelled,
    /// The result would pass the size limit; the rows made by then.
    TooBig(usize),
}

/// Generates `rows` rows in the chosen format. `progress` counts the rows done; an error when
/// `cancel` was set or the result passes `max` bytes (checked every 512 rows).
pub fn generate(spec: &Spec, rows: usize, seed: u64, o: &OutOpts, max: usize, progress: &AtomicUsize, cancel: &AtomicBool) -> Result<Generated, Stop> {
    let started = std::time::Instant::now();
    let names = &spec.names;
    let mut out = String::with_capacity((rows * names.len() * 18).min(256 << 20).min(max));
    let mut preview = Vec::new();
    let delim = o.delim.ch();
    match o.format {
        Format::Json => out.push_str("[\n"),
        Format::Csv => {
            for (i, n) in names.iter().enumerate() {
                if i > 0 {
                    out.push(delim);
                }
                csv_field(n, delim, &mut out);
            }
            out.push_str("\r\n");
        }
        Format::Sql if o.create_table => create_table(spec, o, &mut out),
        Format::Markdown => {
            out.push('|');
            for n in names {
                out.push_str(&format!(" {} |", md_cell(n)));
            }
            out.push_str("\n|");
            for g in &spec.gens {
                out.push_str(if g.numeric() { " ---: |" } else { " --- |" });
            }
            out.push('\n');
        }
        _ => {}
    }
    let cols_sql = names.iter().map(|n| sql_col(n, o.dialect)).collect::<Vec<_>>().join(", ");
    let table = sql_ident(o.table_name(), o.dialect);
    for r in 0..rows {
        if r % 512 == 0 {
            if cancel.load(Ordering::Relaxed) {
                return Err(Stop::Cancelled);
            }
            // The next 512 rows are about as long as those before: stopped ahead of them, the text
            // does not grow (and so double its memory) past the limit first.
            if r > 0 && out.len() + out.len() / r * 512.min(rows - r) > max {
                return Err(Stop::TooBig(r));
            }
            progress.store(r, Ordering::Relaxed);
        }
        let vals = row_values(spec, seed, r as u64);
        if r < PREVIEW_ROWS {
            preview.push(vals.iter().map(|v| v.text()).collect());
        }
        match o.format {
            Format::Json => {
                out.push_str("  ");
                json_obj(names, &vals, &mut out);
                out.push_str(if r + 1 < rows { ",\n" } else { "\n" });
            }
            Format::Ndjson => {
                json_obj(names, &vals, &mut out);
                out.push('\n');
            }
            Format::Csv => {
                for (i, v) in vals.iter().enumerate() {
                    if i > 0 {
                        out.push(delim);
                    }
                    let v = v.text().unwrap_or_default();
                    // The only cell of its row: an empty line would be skipped by most readers.
                    if v.is_empty() && vals.len() == 1 {
                        out.push_str("\"\"");
                    }
                    csv_field(&v, delim, &mut out);
                }
                out.push_str("\r\n");
            }
            Format::Sql => {
                if r % SQL_BATCH == 0 {
                    out.push_str(&format!("INSERT INTO {table} ({cols_sql}) VALUES\n"));
                }
                out.push_str("  (");
                for (i, v) in vals.iter().enumerate() {
                    if i > 0 {
                        out.push_str(", ");
                    }
                    sql_lit(v, o.dialect, &mut out);
                }
                out.push_str(if r % SQL_BATCH == SQL_BATCH - 1 || r + 1 == rows { ");\n" } else { "),\n" });
            }
            Format::Markdown => {
                out.push('|');
                for v in &vals {
                    out.push(' ');
                    out.push_str(&md_cell(&v.text().unwrap_or_default()));
                    out.push_str(" |");
                }
                out.push('\n');
            }
        }
    }
    if o.format == Format::Json {
        out.push_str("]\n");
    }
    progress.store(rows, Ordering::Relaxed);
    let (head, lines) = text_head(&out, TEXT_LINES);
    Ok(Generated {
        head,
        lines,
        text: out,
        headers: names.clone(),
        numeric: spec.gens.iter().map(Gen::numeric).collect(),
        preview,
        rows,
        seed,
        format: o.format,
        millis: started.elapsed().as_millis(),
    })
}

/// The first `n` lines of `s` and the number of lines in all.
pub fn text_head(s: &str, n: usize) -> (String, usize) {
    let total = s.lines().count();
    let end = s.match_indices('\n').nth(n.saturating_sub(1)).map_or(s.len(), |(i, _)| i);
    (s[..end].replace("\r\n", "\n"), total)
}

/// "12,3 KB" style sizes.
pub fn human_size(n: usize) -> String {
    let f = n as f64;
    if n < 1024 {
        format!("{n} B")
    } else if f < 1024.0 * 1024.0 {
        format!("{:.1} KB", f / 1024.0)
    } else {
        format!("{:.1} MB", f / 1024.0 / 1024.0)
    }
}

// ======================================================================================
// Presets and saved sets
// ======================================================================================

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub columns: Vec<Column>,
    pub rows: u32,
    pub out: OutOpts,
    /// The data locale of phones, addresses and companies.
    pub locale: Locale,
    /// The seed as typed: opening the page again gives the same data (blank: a new one).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub seed: String,
}

impl Default for Config {
    fn default() -> Self {
        Config { columns: preset(0).1, rows: 100, out: OutOpts::default(), locale: Locale::Vi, seed: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct NamedSet {
    pub name: String,
    pub columns: Vec<Column>,
    /// The SQL table and the data region the set was saved with (sets from before have none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<Locale>,
}

/// native-tb-fake.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub version: u32,
    pub current: Config,
    pub sets: Vec<NamedSet>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved { version: 1, current: Config::default(), sets: Vec::new() }
    }
}

pub const PRESETS: usize = 3;

/// A built-in column set: (label, columns, table name).
pub fn preset(i: usize) -> (&'static str, Vec<Column>, &'static str) {
    let c = Column::new;
    match i {
        1 => (
            t("Đơn hàng"),
            vec![
                c("id", Kind::Seq).with(|c| c.min = "1001".into()),
                c("order_code", Kind::Uuid),
                c("customer_name", Kind::NameVi),
                c("customer_email", Kind::Email),
                c("phone", Kind::PhoneVn),
                c("total", Kind::Decimal).with(|c| {
                    c.min = "50000".into();
                    c.max = "5000000".into();
                    c.decimals = 0;
                    c.step = "1000".into();
                }),
                c("status", Kind::Enum).with(|c| c.list = "pending, paid, shipped, delivered, cancelled".into()),
                c("shipping_address", Kind::AddressVn),
                c("ordered_at", Kind::DateTime),
                c("note", Kind::LoremVi).with(|c| c.nulls = 60),
            ],
            "orders",
        ),
        2 => (
            t("Sản phẩm"),
            vec![
                c("id", Kind::Seq),
                c("name", Kind::Product),
                c("category", Kind::Product).with(|c| c.option = 1),
                c("price", Kind::Decimal).with(|c| {
                    c.min = "10000".into();
                    c.max = "2000000".into();
                    c.decimals = 0;
                    c.step = "1000".into();
                }),
                c("stock", Kind::Int).with(|c| {
                    c.min = "0".into();
                    c.max = "500".into();
                }),
                c("color", Kind::Color),
                c("supplier", Kind::Company),
                c("image_url", Kind::Url),
                c("is_active", Kind::Bool).with(|c| c.option = 85),
                c("created_at", Kind::Date),
            ],
            "products",
        ),
        _ => (
            t("Hồ sơ người dùng"),
            vec![
                c("id", Kind::Seq),
                c("full_name", Kind::NameVi),
                c("email", Kind::Email).with(|c| c.unique = true),
                c("phone", Kind::PhoneVn),
                c("address", Kind::AddressVn),
                c("birthday", Kind::Date).with(|c| {
                    c.min = "1970-01-01".into();
                    c.max = "2005-12-31".into();
                }),
                c("is_active", Kind::Bool).with(|c| c.option = 80),
                c("created_at", Kind::DateTime),
            ],
            "users",
        ),
    }
}

/// Column sets as a file to share: {"devsuite_fake_templates": 1, "sets": [...]}.
pub fn templates_json(sets: &[NamedSet]) -> String {
    serde_json::to_string_pretty(&serde_json::json!({ "devsuite_fake_templates": 1, "sets": sets })).unwrap_or_default()
}

/// Reads column sets from a file: a templates file, a settings file (its "sets"), one set
/// {"name", "columns"} or a list of sets. Sets without a name or columns are left out.
pub fn parse_templates(text: &str) -> Result<Vec<NamedSet>, String> {
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('﻿')).map_err(|e| tf(format!("JSON không hợp lệ: {}", e)))?;
    let list = match &v {
        serde_json::Value::Object(m) if m.contains_key("sets") => m["sets"].clone(),
        serde_json::Value::Object(_) => serde_json::Value::Array(vec![v.clone()]),
        serde_json::Value::Array(_) => v.clone(),
        _ => serde_json::Value::Null,
    };
    let sets: Vec<NamedSet> = match list {
        serde_json::Value::Array(items) => items.into_iter().filter_map(|x| serde_json::from_value::<NamedSet>(x).ok()).collect(),
        _ => Vec::new(),
    };
    let sets: Vec<NamedSet> = sets
        .into_iter()
        .filter(|s| !s.name.trim().is_empty() && !s.columns.is_empty())
        .map(|mut s| {
            s.name = s.name.trim().to_string();
            for c in &mut s.columns {
                c.nulls = c.nulls.min(100);
            }
            s
        })
        .collect();
    if sets.is_empty() {
        return Err(t("Tệp không có bộ cột nào").to_string());
    }
    Ok(sets)
}

/// What an import did: how many sets were added, and the new names of those whose own was taken.
#[derive(Debug, Default, PartialEq)]
pub struct Merged {
    pub added: usize,
    pub renamed: Vec<String>,
}

/// Adds imported sets. A saved set is never replaced: another one of the same name comes in as
/// "name (2)", and one that is already here (under its name or such a one) is left out.
pub fn merge_sets(sets: &mut Vec<NamedSet>, imported: &[NamedSet]) -> Merged {
    let mut done = Merged::default();
    for s in imported {
        let base = s.name.trim();
        // At most one try per saved set, plus the free name after them.
        for k in 1.. {
            let name = if k == 1 { base.to_string() } else { format!("{base} ({k})") };
            match sets.iter().find(|x| same_name(&x.name, &name)) {
                Some(x) if x.columns == s.columns && x.table == s.table && x.locale == s.locale => break,
                Some(_) => {}
                None => {
                    if k > 1 {
                        done.renamed.push(name.clone());
                    }
                    sets.push(NamedSet { name, ..s.clone() });
                    done.added += 1;
                    break;
                }
            }
        }
    }
    done
}

/// A name for a new column that is not taken yet ("column_3").
pub fn free_name(cols: &[Column], base: &str) -> String {
    let taken = |n: &str| cols.iter().any(|c| same_name(&c.name, n));
    if !taken(base) {
        return base.to_string();
    }
    (2..).map(|i| format!("{base}_{i}")).find(|n| !taken(n)).unwrap_or_default()
}

// ======================================================================================
// Columns from a CREATE TABLE, JSON or a CSV header
// ======================================================================================

/// The words of a column name, folded: "createdAt", "created_at" and "Created At" are all
/// ["created", "at"].
fn name_words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut low = false;
    for c in name.chars() {
        if !c.is_alphanumeric() || (c.is_uppercase() && low) {
            words.push(String::new());
        }
        low = c.is_lowercase() || c.is_numeric();
        if let Some(w) = words.last_mut() {
            w.push_str(&ascii_fold(c.encode_utf8(&mut [0; 4])));
        }
    }
    words.retain(|w| !w.is_empty());
    words
}

/// The type a column name asks for, and its option.
fn kind_of_name(name: &str, loc: Locale) -> Option<(Kind, u8)> {
    let w = name_words(name);
    let has = |xs: &[&str]| w.iter().any(|x| xs.contains(&x.as_str()));
    let all = w.concat();
    let is = |xs: &[&str]| xs.contains(&all.as_str());
    let first = w.first().map_or("", |s| s.as_str());
    let last = w.last().map_or("", |s| s.as_str());
    let vi = loc == Locale::Vi;
    let person = if vi { Kind::NameVi } else { Kind::NameEn };
    Some(match () {
        _ if w.len() > 1 && matches!(first, "is" | "has" | "can") => (Kind::Bool, 50),
        _ if w.len() > 1 && last == "at" || has(&["datetime", "timestamp"]) => (Kind::DateTime, 0),
        _ if has(&["birthday", "birthdate", "dob", "date"]) || is(&["ngaysinh"]) || first == "ngay" => (Kind::Date, 0),
        _ if has(&["email", "mail"]) => (Kind::Email, 0),
        _ if has(&["phone", "mobile", "tel", "sdt"]) || is(&["sodienthoai", "dienthoai"]) => (Kind::PhoneVn, 0),
        _ if has(&["username", "login"]) || is(&["tendangnhap"]) => (Kind::Username, 0),
        _ if has(&["gender", "sex"]) || is(&["gioitinh"]) => (Kind::Gender, 0),
        _ if has(&["url", "link", "website", "avatar", "image"]) => (Kind::Url, 0),
        _ if has(&["ip"]) => (Kind::Ip, 0),
        _ if has(&["uuid", "guid"]) => (Kind::Uuid, 0),
        _ if has(&["color", "colour"]) => (Kind::Color, 0),
        _ if has(&["company", "supplier", "vendor", "employer"]) || is(&["congty"]) => (Kind::Company, 0),
        _ if has(&["address"]) || is(&["diachi"]) => (Kind::AddressVn, 0),
        _ if has(&["street"]) => (Kind::AddressVn, 1),
        _ if vi && has(&["ward"]) => (Kind::AddressVn, 2),
        _ if vi && has(&["district"]) => (Kind::AddressVn, 3),
        _ if has(&["city", "province"]) => (Kind::AddressVn, if vi { 4 } else { 2 }),
        _ if !vi && has(&["state"]) => (Kind::AddressVn, 3),
        _ if !vi && has(&["zip", "zipcode", "postcode"]) => (Kind::AddressVn, 4),
        _ if is(&["firstname", "givenname"]) => (person, 1),
        _ if is(&["lastname", "surname", "familyname"]) => (person, 2),
        _ if is(&["name", "fullname", "hoten", "hovaten"]) || (last == "name" && has(&["full", "customer", "user", "contact", "person", "employee", "author", "owner", "student"])) => (person, 0),
        _ if has(&["status", "state"]) || is(&["trangthai"]) => (Kind::Enum, 0),
        _ if has(&["code", "sku"]) => (Kind::Pattern, 0),
        _ if has(MONEY) => (Kind::Decimal, 0),
        _ if has(&["age", "quantity", "qty", "count", "stock", "year"]) || is(&["soluong"]) => (Kind::Int, 0),
        _ if has(&["active", "enabled", "deleted", "verified"]) => (Kind::Bool, 50),
        _ if has(&["note", "description", "comment", "content"]) || is(&["ghichu", "mota"]) => (if vi { Kind::LoremVi } else { Kind::Lorem }, 1),
        _ => return None,
    })
}

const MONEY: &[&str] = &["price", "amount", "total", "cost", "salary", "balance", "gia"];

/// A column of the type that fits its name and SQL type best ("" when the type is not known).
/// The SQL type decides between numbers, dates and text; the name decides what kind of text.
pub fn guess_column(name: &str, ty: &str, loc: Locale) -> Column {
    let ty = ty.trim();
    let low = ty.to_lowercase();
    let base: String = low.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
    let w = name_words(name);
    let has = |xs: &[&str]| w.iter().any(|x| xs.contains(&x.as_str()));
    let is_id = w.len() == 1 && w[0] == "id";
    let named = kind_of_name(name, loc);
    let (kind, option) = match base.as_str() {
        "bool" | "boolean" | "bit" => (Kind::Bool, 50),
        "tinyint" if low.starts_with("tinyint(1)") => (Kind::Bool, 50),
        "int" | "integer" | "bigint" | "smallint" | "mediumint" | "tinyint" | "int2" | "int4" | "int8" | "serial" | "bigserial" | "smallserial" => {
            if is_id || base.contains("serial") || low.contains("auto_increment") || low.contains("autoincrement") || low.contains("identity") {
                (Kind::Seq, 0)
            } else {
                (Kind::Int, 0)
            }
        }
        "decimal" | "numeric" | "number" | "float" | "float4" | "float8" | "double" | "real" | "money" => (Kind::Decimal, 0),
        "date" => (Kind::Date, 0),
        "datetime" | "datetime2" | "smalldatetime" | "timestamp" | "timestamptz" => (Kind::DateTime, 0),
        "uuid" | "uniqueidentifier" => (Kind::Uuid, 0),
        "inet" => (Kind::Ip, 0),
        "enum" | "set" => (Kind::Enum, 0),
        "" if is_id => (Kind::Seq, 0),
        "" if w.last().is_some_and(|x| x == "id") => (Kind::Int, 0),
        _ if w.last().is_some_and(|x| x == "id") => (Kind::Uuid, 0),
        _ => named.unwrap_or((Kind::Lorem, 1)),
    };
    let mut c = Column::new(name, kind);
    c.option = option;
    // The numbers in the type's brackets: DECIMAL(10,2).
    let size: Vec<u32> = low.split_once('(').and_then(|(_, r)| r.split_once(')')).map(|(a, _)| a.split(',').filter_map(|n| n.trim().parse().ok()).collect()).unwrap_or_default();
    match kind {
        Kind::Email | Kind::Username => c.unique = true,
        Kind::Int => {
            let (lo, hi) = if has(&["age"]) { ("18", "80") } else if has(&["year"]) { ("2000", "2025") } else if base == "tinyint" { ("1", "100") } else { ("1", "1000") };
            c.min = lo.into();
            c.max = hi.into();
        }
        Kind::Decimal => {
            // Digits before the point: values must fit the column.
            let scale = size.get(1).copied().unwrap_or(0);
            let whole = size.first().map_or(18, |p| p.saturating_sub(scale));
            let dong = loc == Locale::Vi && has(MONEY) && whole >= 7;
            c.decimals = if size.is_empty() { if dong { 0 } else { 2 } } else { scale.min(6) as u8 };
            if dong {
                c.min = "10000".into();
                c.max = "2000000".into();
                c.step = "1000".into();
            } else if whole < 4 {
                c.max = (10u32.pow(whole) - 1).to_string();
            }
        }
        Kind::Date if has(&["birthday", "birthdate", "birth", "dob", "sinh"]) => {
            c.min = "1970-01-01".into();
            c.max = "2005-12-31".into();
        }
        Kind::Enum if base == "enum" || base == "set" => {
            // Every second piece between quotes is a value; a comma would split it in our list.
            let ty = ty.replace("''", "’");
            // What follows the bracket (DEFAULT 'x') repeats a value: it is not one more.
            let list: Vec<String> = ty.split('\'').skip(1).step_by(2).take(enum_len(&ty)).map(|s| s.replace(',', " ")).filter(|s| !s.trim().is_empty()).collect();
            if !list.is_empty() {
                c.list = list.join(", ");
            }
        }
        _ => {}
    }
    c
}

/// How many quoted values an ENUM('a','b') type has inside its brackets.
fn enum_len(ty: &str) -> usize {
    let (mut quotes, mut inside) = (0usize, false);
    for c in ty.chars() {
        match c {
            '\'' => {
                inside = !inside;
                quotes += 1;
            }
            ')' if !inside => break,
            _ => {}
        }
    }
    quotes / 2
}

/// SQL without its comments; quoted text is kept as it is.
fn strip_sql_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    let mut quote: Option<char> = None;
    while let Some(c) = it.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
            out.push(c);
            continue;
        }
        match c {
            '\'' | '"' | '`' => {
                quote = Some(c);
                out.push(c);
            }
            '-' if it.peek() == Some(&'-') => {
                for d in it.by_ref() {
                    if d == '\n' {
                        break;
                    }
                }
                out.push(' ');
            }
            '/' if it.peek() == Some(&'*') => {
                it.next();
                let mut star = false;
                for d in it.by_ref() {
                    if star && d == '/' {
                        break;
                    }
                    star = d == '*';
                }
                out.push(' ');
            }
            c => out.push(c),
        }
    }
    out
}

/// An SQL name at the start of `s` without its quotes, and what follows it.
fn sql_name(s: &str) -> (String, &str) {
    let s = s.trim_start();
    let close = match s.chars().next() {
        Some('`') => '`',
        Some('"') => '"',
        Some('[') => ']',
        _ => {
            let end = s.find(|c: char| c.is_whitespace() || c == '(').unwrap_or(s.len());
            return (s[..end].to_string(), &s[end..]);
        }
    };
    // All three opening quotes are one byte long.
    let body = &s[1..];
    match body.find(close) {
        Some(e) => (body[..e].to_string(), &body[e + 1..]),
        None => (body.to_string(), ""),
    }
}

/// The (name, type) pairs and the table name of the first CREATE TABLE in `s`.
fn parse_create_table(s: &str) -> Option<(String, Vec<(String, String)>)> {
    let sql = strip_sql_comments(s);
    // ASCII lower case keeps every byte offset.
    let low = sql.to_ascii_lowercase();
    let create = low.find("create")?;
    let table = create + low[create..].find("table")? + "table".len();
    let open = table + low[table..].find('(')?;
    let mut name = sql[table..open].trim();
    if let Some(rest) = low[table..open].trim().strip_prefix("if not exists") {
        name = name[name.len() - rest.len()..].trim();
    }
    let name = name.split('.').map(|x| x.trim().trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'))).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(".");
    let mut defs = vec![String::new()];
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for c in sql[open + 1..].chars() {
        match (quote, c) {
            (Some(q), _) => {
                if c == q {
                    quote = None;
                }
            }
            (None, '\'' | '"' | '`') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') if depth == 0 => break,
            (None, ')') => depth -= 1,
            (None, ',') if depth == 0 => {
                defs.push(String::new());
                continue;
            }
            _ => {}
        }
        if let Some(d) = defs.last_mut() {
            d.push(c);
        }
    }
    const NOT_COLUMNS: &[&str] = &["primary", "unique", "key", "index", "constraint", "foreign", "check", "fulltext", "spatial", "exclude", "like"];
    let cols = defs
        .iter()
        .map(|d| d.trim())
        .filter(|d| !d.is_empty())
        .filter_map(|d| {
            let (n, rest) = sql_name(d);
            let quoted = d.starts_with(['`', '"', '[']);
            (!n.is_empty() && (quoted || !NOT_COLUMNS.contains(&n.to_ascii_lowercase().as_str()))).then(|| (n, rest.trim().to_string()))
        })
        .collect();
    Some((name, cols))
}

/// The SQL type a JSON value would have, for `guess_column`.
fn json_type(v: &serde_json::Value) -> &'static str {
    match v {
        serde_json::Value::Bool(_) => "boolean",
        serde_json::Value::Number(n) if n.is_f64() => "double",
        serde_json::Value::Number(_) => "bigint",
        serde_json::Value::String(s) if s.len() == 10 && parse_date(s).is_some() => "date",
        serde_json::Value::String(s) if s.get(..19).is_some_and(|h| parse_datetime(h, false).is_some()) => "timestamp",
        serde_json::Value::String(s) if s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() }) => "uuid",
        serde_json::Value::String(_) => "text",
        _ => "",
    }
}

/// More columns than this are left out of a pasted table.
const PASTE_MAX: usize = 300;

/// Columns guessed from pasted text: a CREATE TABLE statement (its table name comes first), a JSON
/// object or list of objects, or a CSV header / one name a line. The error is for the user.
pub fn columns_from_text(text: &str, loc: Locale) -> Result<(Option<String>, Vec<Column>), String> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let low = text.to_ascii_lowercase();
    let (table, defs): (Option<String>, Vec<(String, String)>) = if !text.starts_with(['{', '[']) && low.contains("create") && low.contains("table") && text.contains('(') {
        let (name, defs) = parse_create_table(text).unwrap_or_default();
        ((!name.is_empty()).then_some(name), defs)
    } else if text.starts_with(['{', '[']) {
        // The first value only, so NDJSON works too.
        let v = match serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>().next() {
            Some(Ok(v)) => v,
            Some(Err(e)) => return Err(tf(format!("JSON không hợp lệ: {}", e))),
            None => serde_json::Value::Null,
        };
        let v = match v {
            serde_json::Value::Array(items) => items.into_iter().find(|x| x.is_object()).unwrap_or_default(),
            v => v,
        };
        (None, v.as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), json_type(v).to_string())).collect()).unwrap_or_default())
    } else {
        let head = text.lines().next().unwrap_or("");
        let delim = ['\t', ';', ','].into_iter().find(|d| head.contains(*d));
        let names: Vec<&str> = match delim {
            Some(d) => head.split(d).collect(),
            None => text.lines().collect(),
        };
        (None, names.into_iter().map(|n| (n.trim().trim_matches('"').to_string(), String::new())).collect())
    };
    let mut cols: Vec<Column> = Vec::new();
    for (name, ty) in defs.iter().filter(|d| !d.0.trim().is_empty()).take(PASTE_MAX) {
        let mut c = guess_column(name.trim(), ty, loc);
        c.name = free_name(&cols, &c.name);
        cols.push(c);
    }
    if cols.is_empty() {
        return Err(t("Không tìm thấy cột nào trong đoạn này").to_string());
    }
    Ok((table, cols))
}

/// Adds or replaces (same name, any case) a saved set; returns its index.
pub fn upsert_set(sets: &mut Vec<NamedSet>, name: &str, columns: &[Column]) -> usize {
    let name = name.trim();
    if let Some(i) = sets.iter().position(|s| same_name(&s.name, name)) {
        sets[i].columns = columns.to_vec();
        return i;
    }
    sets.push(NamedSet { name: name.to_string(), columns: columns.to_vec(), ..NamedSet::default() });
    sets.len() - 1
}

// ======================================================================================
// Persistence
// ======================================================================================

fn data_path() -> std::path::PathBuf {
    devsuite_server::default_data_dir().join("native-tb-fake.json")
}

fn shot() -> bool {
    std::env::var_os("DEVSUITE_NATIVE_SHOT").is_some()
}

/// Reads settings text (the app loads through `theme::load_or_keep` and `repair_saved`).
#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_saved(text: &str) -> Option<Saved> {
    let s: Saved = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    Some(repair_saved(s))
}

/// Puts a loaded file's values in range (rows, nameless sets).
fn repair_saved(mut s: Saved) -> Saved {
    s.current.rows = s.current.rows.clamp(1, MAX_ROWS);
    s.sets.retain(|x| !x.name.trim().is_empty());
    s
}

/// The settings, and whether the file must be left alone (it exists but could not be read or
/// parsed: a copy `.bad-<ms>` is made and it is not written over in this run), and the problem
/// to show.
fn load_saved() -> (Saved, bool, Option<String>) {
    // A screenshot run reads settings only from a data folder of its own, never the user's.
    if shot() && std::env::var_os("DEVSUITE_NATIVE_DATA_DIR").is_none_or(|d| d.is_empty()) {
        return (Saved::default(), false, None);
    }
    let k = crate::theme::load_or_keep::<Saved>(&data_path(), !shot());
    (repair_saved(k.value), k.blocked, k.problem)
}

/// Order of saves: a write overtaken by a newer one is dropped, and writes never overlap.
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
static SAVE_LOCK: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

/// Writes through a temp file and a rename ([`crate::theme::write_atomic`]): a failed write never
/// leaves half a file behind.
fn write_atomic(path: &std::path::Path, text: &str) -> Result<(), String> {
    crate::theme::write_atomic(path, text)
}

/// Writes save number `seq` unless a newer one has already been written.
/// Returns whether it wrote; a write that failed does not count as the newest.
fn write_in_order(path: &std::path::Path, text: &str, seq: u64) -> Result<bool, String> {
    let mut last = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if seq <= *last {
        return Ok(false);
    }
    write_atomic(path, text)?;
    *last = seq;
    Ok(true)
}

/// A finished save: its number and the error, if it failed.
type WriteDone = (u64, Option<String>);

/// Saves the settings: on a thread while the tool is open (`report` gets the outcome),
/// synchronously (None) when it closes so the write finishes before the app exits. Returns the
/// number of a save that will report, 0 for none.
fn store_saved(s: &Saved, report: Option<(mpsc::Sender<WriteDone>, egui::Context)>) -> u64 {
    // A screenshot run never writes the user's settings.
    if shot() {
        return 0;
    }
    let Ok(text) = serde_json::to_string_pretty(s) else { return 0 };
    let path = data_path();
    let seq = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let Some((tx, ctx)) = report else {
        let _ = write_in_order(&path, &text, seq);
        return 0;
    };
    std::thread::spawn(move || {
        let _ = tx.send((seq, write_in_order(&path, &text, seq).err()));
        ctx.request_repaint();
    });
    seq
}

// ======================================================================================
// UI
// ======================================================================================

use crate::kit;
use crate::syntax;
use crate::theme::Palette;
use eframe::egui::{self, RichText, Stroke};
use std::sync::{mpsc, Arc};

/// Up to this many rows the output follows the columns as they are edited.
const AUTO_ROWS: u32 = 2_000;
/// From this many rows a run shows its progress.
const SHOW_PROGRESS: u32 = 5_000;

#[derive(Clone, Copy, PartialEq)]
enum View {
    Table,
    Text,
}

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Columns,
    Output,
}

struct Job {
    rx: mpsc::Receiver<Result<Generated, Stop>>,
    progress: Arc<AtomicUsize>,
    cancel: Arc<AtomicBool>,
    total: usize,
    key: String,
    /// The key without the output options (see `State::data_key`).
    data: String,
}

pub struct State {
    loaded: bool,
    saved: Saved,
    last_saved: Option<Saved>,
    /// The save on its way (0: none), and where saves report.
    writing: u64,
    writes: (mpsc::Sender<WriteDone>, mpsc::Receiver<WriteDone>),
    /// What could not be saved: not tried again before the next change (closing tries once more).
    failed: Option<Saved>,
    dirty_at: Option<f64>,
    seed: u64,
    seed_text: String,
    job: Option<Job>,
    out: Option<Arc<Generated>>,
    /// The config and seed `out` was made from.
    out_key: String,
    out_data: String,
    /// The key of the run the user cancelled: it is not started again by itself.
    stopped_key: String,
    /// The last key seen, and since when (egui time): automatic runs wait for edits to settle.
    seen_key: String,
    seen_at: f64,
    view: View,
    pane: Pane,
    set_name: String,
    save_rx: Option<mpsc::Receiver<Result<std::path::PathBuf, String>>>,
    focus_col: Option<usize>,
    /// A column-set file being imported or exported on a thread.
    tpl_rx: Option<mpsc::Receiver<TplMsg>>,
    /// The saved set whose delete button was pressed once (a second press deletes it).
    confirm_set: Option<usize>,
    /// When "remove all columns" was pressed once (egui time); a second press within 4 s clears.
    confirm_clear: Option<f64>,
    /// The "columns from text" dialog: open or not (its text stays when it is closed by mistake),
    /// the text and what was read from it.
    paste_open: bool,
    paste_text: String,
    paste: Option<Result<(Option<String>, Vec<Column>), String>>,
    /// Which of the wrong columns "go to" shows next.
    err_at: usize,
    /// Test switch (screenshots only): the column-set menu is held open.
    test_sets: bool,
    /// The columns (table name and region) before the last preset / set load, column delete or clear:
    /// "Hoàn tác" (Ctrl+Z) puts them back.
    undo: Option<(Vec<Column>, String, Locale)>,
    /// The settings file exists but could not be read or parsed: it is never written in this run.
    keep: bool,
    /// The preview's cut texts and column widths, for the result and pixel scale they were measured at.
    grid: Option<(Arc<Generated>, f32, Grid)>,
    /// The text view's colours.
    hl: syntax::Cache,
}

/// What the column-set file threads report. An empty error means the dialog was cancelled.
enum TplMsg {
    Imported(Result<Vec<NamedSet>, String>),
    Exported(Result<std::path::PathBuf, String>),
}

/// How long a "press again to confirm" stays armed, in seconds.
const CONFIRM_SECS: f64 = 4.0;

impl Default for State {
    fn default() -> Self {
        let seed = if shot() { 20_261_212 } else { fresh_seed() };
        // Test switch: "table" / "text" opens that view of the result, "paste" the dialog with a
        // sample and "sets" the column-set menu (screenshots).
        let test_view = std::env::var("DEVSUITE_NATIVE_FAKE_VIEW").ok().filter(|v| !v.is_empty());
        let test = |s: &str| shot() && test_view.as_deref() == Some(s);
        let paste_text = if test("paste") {
            "CREATE TABLE shop.customers (\n  id BIGINT PRIMARY KEY,\n  full_name VARCHAR(120) NOT NULL,\n  email VARCHAR(255) UNIQUE,\n  level ENUM('new','silver','gold') DEFAULT 'new',\n  balance DECIMAL(12,2),\n  created_at TIMESTAMP\n);".to_string()
        } else {
            String::new()
        };
        State {
            paste_open: test("paste"),
            paste: test("paste").then(|| columns_from_text(&paste_text, Locale::Vi)),
            paste_text,
            err_at: 0,
            test_sets: test("sets"),
            out_data: String::new(),
            stopped_key: String::new(),
            loaded: false,
            saved: Saved::default(),
            last_saved: None,
            writing: 0,
            writes: mpsc::channel(),
            failed: None,
            dirty_at: None,
            seed,
            seed_text: seed.to_string(),
            job: None,
            out: None,
            out_key: String::new(),
            seen_key: String::new(),
            seen_at: 0.0,
            view: if test_view.as_deref() == Some("text") { View::Text } else { View::Table },
            pane: if matches!(test_view.as_deref(), Some("table" | "text")) { Pane::Output } else { Pane::Columns },
            set_name: String::new(),
            save_rx: None,
            focus_col: None,
            tpl_rx: None,
            confirm_set: None,
            confirm_clear: None,
            undo: None,
            keep: false,
            grid: None,
            hl: syntax::Cache::default(),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(j) = &self.job {
            j.cancel.store(true, Ordering::Relaxed);
        }
        // A save still on its way may fail, or be cut off when the app exits: written again here.
        if self.loaded && !self.keep && (self.writing != 0 || self.last_saved.as_ref() != Some(&self.saved)) {
            store_saved(&self.saved, None);
        }
    }
}

fn err_color(p: &Palette) -> egui::Color32 {
    crate::theme::readable(kit::RED, p.bg, p.fg, 4.5)
}

/// The width of `s` on one line.
fn text_w(ui: &egui::Ui, s: &str, font: egui::FontId) -> f32 {
    ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font, egui::Color32::WHITE).size().x)
}

/// In a wrapping row: goes to the next row now when less than `w` is left, so things that belong
/// together (a caption and its field) are not split over two rows.
fn keep_together(ui: &mut egui::Ui, w: f32) {
    if ui.cursor().left() > ui.max_rect().left() + 0.5 && ui.available_size_before_wrap().x < w {
        ui.end_row();
        ui.set_row_height(30.0);
    }
}

/// A caption that stays on the same row as the `w` wide field after it (in a wrapping row).
fn cap_for(ui: &mut egui::Ui, p: &Palette, s: &str, w: f32) {
    let need = text_w(ui, s, egui::FontId::proportional(12.0)) + ui.spacing().item_spacing.x + w;
    keep_together(ui, need);
    cap(ui, p, s);
}

/// A small caption in front of a field.
fn cap(ui: &mut egui::Ui, p: &Palette, s: &str) {
    ui.label(RichText::new(s).size(12.0).color(p.fg2));
}

fn field(ui: &mut egui::Ui, s: &mut String, w: f32, hint: &str) -> egui::Response {
    ui.add(egui::TextEdit::singleline(s).desired_width(w).min_size(egui::vec2(0.0, 30.0)).align(egui::Align2::LEFT_CENTER).hint_text(hint))
}

/// What a combo box needs besides its text: the button's side padding, the arrow and its gap.
const COMBO_EXTRA: f32 = 45.0;

/// The text of a combo box `w` wide, cut with "…" when it is longer: egui widens the box for a
/// long text instead, over whatever comes next. The second value is the full text when cut.
fn combo_text<'a>(ui: &egui::Ui, s: &'a str, w: f32) -> (String, Option<&'a str>) {
    let short = kit::elide(ui, s, w - COMBO_EXTRA, 13.0);
    let full = (short != s).then_some(s);
    (short, full)
}

fn combo(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, v: &mut u8, items: &[&str], w: f32) -> bool {
    let before = *v;
    let (text, full) = combo_text(ui, items.get(*v as usize).copied().unwrap_or(""), w);
    let r = egui::ComboBox::from_id_salt(id).width(w).selected_text(text).show_ui(ui, |ui| {
        for (i, s) in items.iter().enumerate() {
            ui.selectable_value(v, i as u8, *s);
        }
    });
    if let Some(full) = full {
        r.response.on_hover_text(full);
    }
    *v != before
}

impl State {
    fn key(&self) -> String {
        format!("{}#{}", self.data_key(), serde_json::to_string(&self.saved.current.out).unwrap_or_default())
    }

    /// The key without the output options: the same data in another format has the same one.
    fn data_key(&self) -> String {
        let c = &self.saved.current;
        format!("{}#{}#{:?}#{}", serde_json::to_string(&c.columns).unwrap_or_default(), c.rows, c.locale, self.seed)
    }

    /// Shows column `i`: its card scrolls into view with the cursor in its name.
    fn go_to(&mut self, ctx: &egui::Context, i: usize) {
        self.focus_col = Some(i);
        self.pane = Pane::Columns;
        ctx.request_repaint();
    }

    /// Starts a run with the current columns and seed (a running one is cancelled).
    fn start(&mut self, ctx: &egui::Context) {
        let spec = match compile_in(&self.saved.current.columns, self.saved.current.locale) {
            Ok(s) => s,
            Err(errs) => {
                // Ctrl+Enter or a new seed with a column in error: say why nothing happens, and
                // show the first one.
                if self.saved.current.columns.is_empty() {
                    kit::toast(ctx, kit::Kind::Error, t("Chưa có cột nào"));
                    return;
                }
                kit::toast(ctx, kit::Kind::Error, t("Sửa các cột báo lỗi rồi bấm Tạo dữ liệu."));
                if let Some((i, _)) = errs.first() {
                    self.go_to(ctx, *i);
                }
                return;
            }
        };
        if let Some(j) = self.job.take() {
            j.cancel.store(true, Ordering::Relaxed);
        }
        let rows = self.saved.current.rows.clamp(1, MAX_ROWS) as usize;
        let opts = self.saved.current.out.clone();
        let seed = self.seed;
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(AtomicUsize::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (pg, cn, ctx2) = (progress.clone(), cancel.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("tb-fake-gen".into()).spawn(move || {
            let r = generate(&spec, rows, seed, &opts, MAX_OUT, &pg, &cn);
            let _ = tx.send(r);
            ctx2.request_repaint();
        });
        if spawned.is_err() {
            kit::toast(ctx, kit::Kind::Error, t("Không khởi chạy được luồng tạo dữ liệu"));
            return;
        }
        self.job = Some(Job { rx, progress, cancel, total: rows, key: self.key(), data: self.data_key() });
        self.stopped_key.clear();
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(j) = &self.job {
            match j.rx.try_recv() {
                Ok(Ok(g)) => {
                    self.out_key = j.key.clone();
                    self.out_data = j.data.clone();
                    self.out = Some(Arc::new(g));
                    self.job = None;
                }
                Ok(Err(stop)) => {
                    self.stopped_key = j.key.clone();
                    self.job = None;
                    if let Stop::TooBig(rows) = stop {
                        kit::toast(ctx, kit::Kind::Error, tf(format!("Kết quả vượt {} nên đã dừng ở dòng {}. Hãy giảm số dòng hoặc số cột.", human_size(MAX_OUT), rows)));
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    // The run died: keep its key, or the automatic run would start it again forever.
                    self.out_key = j.key.clone();
                    self.out = None;
                    self.job = None;
                    kit::toast(ctx, kit::Kind::Error, t("Không tạo được dữ liệu"));
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(80)),
            }
        }
        if let Some(rx) = &self.save_rx {
            match rx.try_recv() {
                Ok(Ok(path)) => {
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu vào {}", path.display())));
                    self.save_rx = None;
                }
                Ok(Err(e)) => {
                    if !e.is_empty() {
                        kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được tệp: {}", e)));
                    }
                    self.save_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.save_rx = None,
                // The save thread wakes the UI when it is done.
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
    }

    /// Small runs follow the edits by themselves, a moment after the last change.
    fn auto_run(&mut self, ctx: &egui::Context, now: f64) {
        let key = self.key();
        if key != self.seen_key {
            self.seen_key = key.clone();
            self.seen_at = now;
        }
        let pending = self.job.as_ref().map(|j| &j.key).unwrap_or(&self.out_key);
        if *pending == key || self.stopped_key == key {
            return;
        }
        // A big result still follows a change of format, table name or delimiter: the data stays
        // the same, and until then Copy and Save would give the old format.
        let follow = self.saved.current.rows <= AUTO_ROWS || *self.job.as_ref().map_or(&self.out_data, |j| &j.data) == self.data_key();
        if !follow || compile_in(&self.saved.current.columns, self.saved.current.locale).is_err() {
            return;
        }
        if now - self.seen_at >= 0.3 {
            self.start(ctx);
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(320));
        }
    }

    /// Notes how a save ended. After a failed one the settings count as not saved again.
    fn save_done(&mut self, (seq, error): WriteDone) -> Option<String> {
        // One overtaken by a newer save does not matter.
        if seq != self.writing {
            return None;
        }
        self.writing = 0;
        if error.is_some() {
            self.failed = self.last_saved.take();
        }
        error
    }

    fn persist(&mut self, ctx: &egui::Context, now: f64) {
        while let Ok(done) = self.writes.1.try_recv() {
            if let Some(e) = self.save_done(done) {
                kit::toast(ctx, kit::Kind::Error, tf(format!("Không lưu được cài đặt của trang này: {}. Sẽ thử lại khi có thay đổi mới hoặc khi đóng trang.", e)));
            }
        }
        if self.keep || self.last_saved.as_ref() == Some(&self.saved) || self.failed.as_ref() == Some(&self.saved) {
            self.dirty_at = None;
            return;
        }
        let at = *self.dirty_at.get_or_insert(now);
        if now - at > 0.8 {
            self.writing = store_saved(&self.saved, Some((self.writes.0.clone(), ctx.clone())));
            self.failed = None;
            self.last_saved = Some(self.saved.clone());
            self.dirty_at = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(900));
        }
    }

    fn new_seed(&mut self, ctx: &egui::Context) {
        self.seed = fresh_seed();
        self.seed_text = self.seed.to_string();
        self.saved.current.seed = self.seed_text.clone();
        self.start(ctx);
    }

    fn copy(&self, ctx: &egui::Context) {
        if let Some(o) = &self.out {
            ctx.copy_text(o.text.clone());
            kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã sao chép {} dòng ({})", o.rows, human_size(o.text.len()))));
        } else {
            kit::toast(ctx, kit::Kind::Info, t("Chưa có dữ liệu"));
        }
    }

    fn save_file(&mut self, ctx: &egui::Context) {
        let Some(o) = self.out.clone() else {
            kit::toast(ctx, kit::Kind::Info, t("Chưa có dữ liệu"));
            return;
        };
        if self.save_rx.is_some() {
            return;
        }
        let bom = o.format == Format::Csv && self.saved.current.out.bom;
        let name = match o.format {
            Format::Sql => format!("{}.sql", self.saved.current.out.table_name().replace(['.', '/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_")),
            f => format!("data.{}", f.ext()),
        };
        let title = t("Lưu dữ liệu mẫu");
        let (tx, rx) = mpsc::channel();
        self.save_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let ext = o.format.ext();
            let Some(path) = rfd::FileDialog::new().set_title(title).set_file_name(&name).add_filter(ext.to_uppercase(), &[ext]).add_filter("All files", &["*"]).save_file() else {
                let _ = tx.send(Err(String::new()));
                ctx.request_repaint();
                return;
            };
            // Through a temp file and a rename: a failed write never leaves half a file behind.
            let r = if bom { write_atomic(&path, &format!("\u{feff}{}", o.text)) } else { write_atomic(&path, &o.text) };
            let _ = tx.send(r.map(|_| path).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
    }

    /// Picks a column-set file on a thread and reads its sets.
    fn import_templates(&mut self, ctx: &egui::Context) {
        if self.tpl_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.tpl_rx = Some(rx);
        let ctx = ctx.clone();
        let title = t("Nhập bộ cột");
        std::thread::spawn(move || {
            let r = match rfd::FileDialog::new().set_title(title).add_filter("JSON", &["json"]).add_filter("All files", &["*"]).pick_file() {
                None => Err(String::new()),
                Some(path) => match std::fs::metadata(&path) {
                    Ok(m) if m.len() > 8 * 1024 * 1024 => Err(t("Tệp quá lớn cho một bộ cột").to_string()),
                    _ => std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|text| parse_templates(&text)),
                },
            };
            let _ = tx.send(TplMsg::Imported(r));
            ctx.request_repaint();
        });
    }

    /// Writes the saved sets (or, with none saved, the current columns) to a file.
    fn export_templates(&mut self, ctx: &egui::Context) {
        if self.tpl_rx.is_some() {
            return;
        }
        let sets = if self.saved.sets.is_empty() {
            let c = &self.saved.current;
            vec![NamedSet { name: c.out.table_name().to_string(), columns: c.columns.clone(), table: Some(c.out.table.clone()), locale: Some(c.locale) }]
        } else {
            self.saved.sets.clone()
        };
        let text = templates_json(&sets);
        let (tx, rx) = mpsc::channel();
        self.tpl_rx = Some(rx);
        let ctx = ctx.clone();
        let title = t("Xuất bộ cột");
        std::thread::spawn(move || {
            let r = match rfd::FileDialog::new().set_title(title).set_file_name("fake-data-columns.json").add_filter("JSON", &["json"]).save_file() {
                None => Err(String::new()),
                Some(path) => write_atomic(&path, &text).map(|_| path).map_err(|e| e.to_string()),
            };
            let _ = tx.send(TplMsg::Exported(r));
            ctx.request_repaint();
        });
    }

    fn poll_templates(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.tpl_rx else { return };
        let msg = match rx.try_recv() {
            Ok(m) => m,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.tpl_rx = None;
                return;
            }
        };
        self.tpl_rx = None;
        match msg {
            TplMsg::Imported(Ok(sets)) => {
                let m = merge_sets(&mut self.saved.sets, &sets);
                self.confirm_set = None;
                if m.added == 0 {
                    kit::toast(ctx, kit::Kind::Info, t("Các bộ cột trong tệp đều đã có sẵn"));
                } else if m.renamed.is_empty() {
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã nhập {} bộ cột", m.added)));
                } else {
                    let names = m.renamed.iter().take(5).map(String::as_str).collect::<Vec<_>>().join(", ");
                    let more = if m.renamed.len() > 5 { ", …" } else { "" };
                    kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã nhập {} bộ cột. Tên đã có nên lưu thành: {}{}", m.added, names, more)));
                }
            }
            TplMsg::Exported(Ok(path)) => kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã lưu vào {}", path.display()))),
            TplMsg::Imported(Err(e)) | TplMsg::Exported(Err(e)) => {
                if !e.is_empty() {
                    kit::toast(ctx, kit::Kind::Error, e);
                }
            }
        }
    }

    /// Remembers the columns before a change that replaces or removes them.
    fn snapshot(&mut self) {
        self.undo = Some((self.saved.current.columns.clone(), self.saved.current.out.table.clone(), self.saved.current.locale));
    }

    /// Puts back the columns from before the last replace / remove (and keeps the current ones,
    /// so a second undo redoes).
    fn undo(&mut self, ctx: &egui::Context) {
        let Some((cols, table, locale)) = self.undo.take() else { return };
        self.snapshot();
        self.saved.current.columns = cols;
        self.saved.current.out.table = table;
        self.saved.current.locale = locale;
        self.confirm_clear = None;
        self.focus_col = None;
        kit::toast(ctx, kit::Kind::Info, t("Đã khôi phục các cột"));
    }

    /// Replaces the columns, and the table name and region that come with them.
    fn load_columns(&mut self, cols: Vec<Column>, table: Option<&str>, locale: Option<Locale>) {
        if self.saved.current.columns != cols {
            self.snapshot();
        }
        if let Some(l) = locale {
            self.saved.current.locale = l;
        }
        self.saved.current.columns = cols;
        if let Some(tb) = table {
            self.saved.current.out.table = tb.to_string();
        }
        self.focus_col = None;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let ctx = ui.ctx().clone();
        if !self.loaded {
            self.loaded = true;
            let (saved, keep, problem) = load_saved();
            self.saved = saved;
            self.keep = keep;
            if let Some(m) = problem {
                // The broken file is kept (and copied): this run's changes are not saved.
                kit::toast(&ctx, kit::Kind::Error, m);
            }
            self.last_saved = Some(self.saved.clone());
            if let Some(s) = seed_from_text(&self.saved.current.seed) {
                self.seed = s;
                self.seed_text = self.saved.current.seed.clone();
            }
        }
        let now = ctx.input(|i| i.time);
        self.poll(&ctx);
        self.paste_ui(&ctx, p);
        // The dialog has the keys while it is open.
        let keys = !self.paste_open;
        if keys && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
            self.start(&ctx);
        }
        let (save, copy) = ctx.input_mut(|i| {
            (
                i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S)),
                i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::C)),
            )
        });
        if save && keys {
            self.save_file(&ctx);
        }
        if copy && keys {
            self.copy(&ctx);
        }
        // Ctrl+Z while no text field has the keys (a field keeps its own undo).
        if keys && self.undo.is_some() && !ctx.egui_wants_keyboard_input() && ctx.input_mut(|i| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z))) {
            self.undo(&ctx);
        }
        self.poll_templates(&ctx);
        if self.confirm_clear.is_some_and(|at| now - at > CONFIRM_SECS) {
            self.confirm_clear = None;
        }
        ui.spacing_mut().interact_size.y = 30.0;
        // One pane at a time below this width.
        let narrow = ui.available_width() < 820.0;
        let y = self.toolbar(ui, p, narrow);
        ui.painter().hline(ui.max_rect().x_range(), y + 0.5, Stroke::new(1.0, p.border));
        let mut full = ui.available_rect_before_wrap();
        full.min.y = (y + 1.0).min(full.max.y);
        if !narrow && self.saved.current.columns.is_empty() && self.out.is_none() && self.job.is_none() {
            // Nothing to show on the right: one empty state, not two side by side.
            ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| self.columns_ui(ui, p));
        } else if !narrow {
            let lw = (full.width() * 0.44).clamp(380.0, 560.0);
            let left = egui::Rect::from_min_size(full.min, egui::vec2(lw, full.height()));
            let right = egui::Rect::from_min_max(egui::pos2(left.right() + 1.0, full.top()), full.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(left), |ui| self.columns_ui(ui, p));
            ui.painter().vline(left.right() + 0.5, full.y_range(), Stroke::new(1.0, p.border));
            ui.scope_builder(egui::UiBuilder::new().max_rect(right), |ui| self.output_ui(ui, p, false));
        } else {
            ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| match self.pane {
                Pane::Columns => {
                    egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 0 }).show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                            self.pane_seg(ui, p);
                            ui.add_space(8.0);
                            self.region_seg(ui, p);
                        });
                    });
                    self.columns_ui(ui, p);
                }
                // The result has the same switch in its own first row, next to its other buttons.
                Pane::Output => self.output_ui(ui, p, true),
            });
        }
        ui.advance_cursor_after_rect(full);
        self.auto_run(&ctx, now);
        self.persist(&ctx, now);
    }

    /// Columns or result, in a narrow window.
    fn pane_seg(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let cols = tf(format!("Cột ({})", self.saved.current.columns.len()));
        kit::seg(ui, p, &mut self.pane, &[(Pane::Columns, cols.as_str()), (Pane::Output, t("Kết quả"))]);
    }

    /// Where the people, phones and addresses are from.
    fn region_seg(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let w = seg_w(ui, &[t("Việt Nam"), t("Mỹ")]);
        cap_for(ui, p, t("Vùng"), w);
        kit::seg(ui, p, &mut self.saved.current.locale, &[(Locale::Vi, t("Việt Nam")), (Locale::En, t("Mỹ"))]);
    }

    /// The dialog that makes columns from a CREATE TABLE, JSON or a CSV header.
    fn paste_ui(&mut self, ctx: &egui::Context, p: &Palette) {
        if !self.paste_open {
            return;
        }
        let loc = self.saved.current.locale;
        let some = !self.saved.current.columns.is_empty();
        // Some(true): replace the columns, Some(false): add to them.
        let mut done: Option<bool> = None;
        let mut close = false;
        let frame = egui::Frame::new().fill(p.bg).stroke(Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(18);
        let resp = egui::Modal::new(egui::Id::NULL.with("tb-fake-paste")).frame(frame).show(ctx, |ui| {
            let screen = ctx.content_rect();
            ui.set_width(560.0_f32.min(screen.width() - 80.0).max(240.0));
            ui.label(RichText::new(t("Tạo cột từ bảng có sẵn")).size(16.0).family(crate::theme::semibold()));
            ui.add_space(2.0);
            ui.label(RichText::new(t("Dán câu lệnh CREATE TABLE, một đối tượng JSON hoặc dòng tiêu đề CSV. Kiểu dữ liệu được đoán theo tên và kiểu của cột.")).size(12.0).color(p.fg2));
            ui.add_space(8.0);
            let h = (screen.height() - 330.0).clamp(80.0, 260.0);
            egui::ScrollArea::vertical().id_salt("tb-fake-paste-text").max_height(h).show(ui, |ui| {
                let id = egui::Id::NULL.with("tb-fake-paste-edit");
                if crate::tb_encode::take_big_paste(ctx, id, &mut self.paste_text) {
                    self.paste = Some(columns_from_text(&self.paste_text, loc));
                }
                if crate::tb_encode::too_long_to_edit(&self.paste_text) {
                    if kit::btn(ui, p, "close", t("Xoá hết")).clicked() {
                        self.paste_text.clear();
                        self.paste = None;
                    }
                    crate::tb_encode::long_text(ui, p, &self.paste_text, 0.0);
                    return;
                }
                let r = ui.add(egui::TextEdit::multiline(&mut self.paste_text).id(id).code_editor().desired_width(f32::INFINITY).desired_rows(10).hint_text("CREATE TABLE users (id INT, email VARCHAR(255), …)"));
                if r.changed() {
                    self.paste = (!self.paste_text.trim().is_empty()).then(|| columns_from_text(&self.paste_text, loc));
                }
                if self.paste_text.is_empty() && ctx.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
            });
            ui.add_space(6.0);
            let (line, color) = match &self.paste {
                None => (String::new(), p.fg2),
                Some(Err(e)) => (e.clone(), err_color(p)),
                Some(Ok((_, cols))) => (format!("{}  ·  {}", tf(format!("{} cột", cols.len())), cols.iter().map(|c| format!("{}: {}", c.name, c.kind.label_in(loc))).collect::<Vec<_>>().join("  ·  ")), p.fg2),
            };
            // One line always, so the buttons do not move while typing.
            let short = kit::elide(ui, &line, ui.available_width() - 2.0, 12.0);
            let r = ui.add_sized([ui.available_width(), 18.0], |ui: &mut egui::Ui| ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| ui.label(RichText::new(&short).size(12.0).color(color))).inner);
            if short != line {
                r.on_hover_text(line);
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ok = matches!(self.paste, Some(Ok(_)));
                    let main = if some { t("Thay các cột") } else { t("Thêm cột") };
                    if ui.add_enabled(ok, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "", main)).clicked() {
                        done = Some(true);
                    }
                    if some && ui.add_enabled(ok, |ui: &mut egui::Ui| kit::btn(ui, p, "", t("Thêm vào cuối"))).clicked() {
                        done = Some(false);
                    }
                    if kit::btn(ui, p, "", t("Huỷ")).clicked() {
                        close = true;
                    }
                });
            });
        });
        if let Some(replace) = done {
            if let Some(Ok((table, cols))) = self.paste.take() {
                let n = cols.len();
                if replace {
                    self.load_columns(cols, table.as_deref(), None);
                } else {
                    self.snapshot();
                    let mine = &mut self.saved.current.columns;
                    let at = mine.len();
                    for mut c in cols {
                        c.name = free_name(mine, &c.name);
                        mine.push(c);
                    }
                    self.focus_col = Some(at);
                }
                self.pane = Pane::Columns;
                kit::toast(ctx, kit::Kind::Ok, tf(format!("Đã tạo {} cột", n)));
            }
            self.paste_text.clear();
            close = true;
        }
        if close || resp.should_close() {
            self.paste_open = false;
        }
    }

    /// Opens the dialog, reading its kept text again (the region may have changed).
    fn open_paste(&mut self) {
        self.paste_open = true;
        self.paste = (!self.paste_text.trim().is_empty()).then(|| columns_from_text(&self.paste_text, self.saved.current.locale));
    }

    /// The toolbar; returns its bottom edge.
    fn toolbar(&mut self, ui: &mut egui::Ui, p: &Palette, narrow: bool) -> f32 {
        let ctx = ui.ctx().clone();
        let bar = egui::Frame::new().fill(p.panel).inner_margin(egui::Margin { left: 12, right: 12, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                let ok = compile_in(&self.saved.current.columns, self.saved.current.locale).is_ok();
                let none = self.saved.current.columns.is_empty();
                let label = if self.out.is_some() && self.out_key == self.key() { t("Tạo lại") } else { t("Tạo dữ liệu") };
                // Rows, seed and the run button stay on one row: all of them go to the next when
                // they do not fit. Captions 12 px, the button's semibold 13 px text in 13 px
                // padding, then the fields (86, 96), the new-seed button (30), the keyboard icon
                // (24) and six 8 px gaps.
                let small = egui::FontId::proportional(12.0);
                let run_w = text_w(ui, t("Số dòng"), small.clone()) + text_w(ui, t("Hạt"), small) + text_w(ui, label, egui::FontId::new(13.0, crate::theme::semibold())) + 26.0 + 86.0 + 96.0 + 30.0 + 24.0 + 6.0 * 8.0;
                let run_btn = |ui: &mut egui::Ui| {
                    let why = if none { t("Chưa có cột nào") } else { t("Sửa các cột báo lỗi rồi bấm Tạo dữ liệu.") };
                    ui.add_enabled(ok, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "", label))
                        .on_hover_text(t("Tạo với hạt hiện tại (Ctrl+Enter); cùng hạt cho ra cùng dữ liệu"))
                        .on_disabled_hover_text(why)
                        .clicked()
                };
                // In a narrow window the menus lose their labels when that keeps one row (46 px:
                // a button's icon and padding).
                let names = [Some(t("Mẫu")), Some(t("Bộ cột")), self.keep.then(|| t("Chưa lưu cài đặt")), self.undo.is_some().then(|| t("Hoàn tác"))];
                let menus: f32 = names.iter().flatten().map(|s| text_w(ui, s, egui::FontId::proportional(13.0)) + 46.0 + 8.0).sum();
                let short = narrow && ui.available_width() < menus + run_w;
                // Not even then (a split view): the run button goes next to the menus, so there are
                // two rows and not three.
                let tight = short && ui.available_width() < names.iter().flatten().count() as f32 * 38.0 + run_w;
                let lab = |s: &'static str| if short { "" } else { s };
                let tip = |r: egui::Response, s: &str| if short { r.on_hover_text(s) } else { r };
                // Presets.
                let b = kit::btn(ui, p, "table", lab(t("Mẫu")));
                let b = tip(b, t("Mẫu"));
                egui::Popup::menu(&b).show(|ui| {
                    ui.set_min_width(200.0);
                    for i in 0..PRESETS {
                        let (label, cols, table) = preset(i);
                        if ui.button(format!("{}  ·  {}", label, tf(format!("{} cột", cols.len())))).clicked() {
                            self.load_columns(cols, Some(table), None);
                        }
                    }
                    ui.separator();
                    if ui.button(t("Từ CREATE TABLE, JSON, CSV…")).clicked() {
                        self.open_paste();
                    }
                });
                // Saved sets. The list icon alone: a disk would read as "save the file".
                let b = kit::btn(ui, p, "list", lab(t("Bộ cột")));
                let b = tip(b, t("Bộ cột"));
                if self.test_sets {
                    egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&b));
                }
                let open = egui::Popup::menu(&b).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                    const MENU_W: f32 = 320.0;
                    ui.set_width(MENU_W);
                    // A menu takes the borders off its widgets, the name field's too: it looked
                    // like loose text.
                    let line = Stroke::new(1.0, crate::theme::border2(p));
                    ui.visuals_mut().widgets.inactive.bg_stroke = line;
                    ui.visuals_mut().widgets.hovered.bg_stroke = line;
                    if self.saved.sets.is_empty() {
                        ui.label(RichText::new(t("Chưa lưu bộ cột nào")).color(p.fg3));
                    }
                    let mut remove = None;
                    let mut load = None;
                    let armed = self.confirm_set;
                    let mut arm = None;
                    egui::ScrollArea::vertical().id_salt("tb-fake-sets").max_height(280.0).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (i, s) in self.saved.sets.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                let on = armed == Some(i);
                                // Less the delete button, and the scroll bar when there is one.
                                let bar = if self.saved.sets.len() > 8 { 12.0 } else { 0.0 };
                                if set_row(ui, p, s, MENU_W - 24.0 - 4.0 - bar, on).clicked() {
                                    load = Some(i);
                                }
                                let tip = if on { t("Bấm lần nữa để xoá bộ cột này") } else { t("Xoá bộ cột này") };
                                if kit::icon_btn_on(ui, p, "trash", tip, on).clicked() {
                                    if on {
                                        remove = Some(i);
                                    } else {
                                        arm = Some(i);
                                    }
                                }
                            });
                        }
                    });
                    if let Some(i) = load {
                        let s = self.saved.sets[i].clone();
                        self.load_columns(s.columns, s.table.as_deref(), s.locale);
                        // Saving again updates this set.
                        self.set_name = s.name;
                        ui.close();
                    }
                    if arm.is_some() {
                        self.confirm_set = arm;
                    }
                    if let Some(i) = remove {
                        self.confirm_set = None;
                        let s = self.saved.sets.remove(i);
                        kit::toast(ui.ctx(), kit::Kind::Info, tf(format!("Đã xoá bộ cột \"{}\"", s.name)));
                    }
                    ui.separator();
                    ui.label(RichText::new(t("Lưu các cột hiện tại thành bộ:")).size(12.0).color(p.fg2));
                    ui.horizontal(|ui| {
                        // A set of this name is replaced: the button says so.
                        let old = self.saved.sets.iter().any(|s| same_name(&s.name, &self.set_name));
                        let save_label = if old { t("Ghi đè") } else { t("Lưu") };
                        // The field takes what the button (13 px padding a side) leaves.
                        let bw = text_w(ui, save_label, egui::FontId::new(13.0, crate::theme::semibold())) + 26.0;
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let r = field(ui, &mut self.set_name, MENU_W - bw - 8.0, t("Tên bộ cột"));
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let ok = !self.set_name.trim().is_empty() && !self.saved.current.columns.is_empty();
                        let mut save = ui.add_enabled(ok, |ui: &mut egui::Ui| kit::primary_btn(ui, p, "", save_label));
                        if old {
                            save = save.on_hover_text(t("Đã có bộ cột tên này; các cột hiện tại sẽ thay nó"));
                        }
                        // Enter never replaces a set unseen: that takes the button.
                        if ok && (save.clicked() || (enter && !old)) {
                            let name = self.set_name.trim().to_string();
                            let cols = self.saved.current.columns.clone();
                            let i = upsert_set(&mut self.saved.sets, &name, &cols);
                            self.saved.sets[i].table = Some(self.saved.current.out.table.clone());
                            self.saved.sets[i].locale = Some(self.saved.current.locale);
                            kit::toast(ui.ctx(), kit::Kind::Ok, tf(format!("Đã lưu bộ cột \"{}\"", name)));
                            self.set_name.clear();
                        }
                    });
                    ui.separator();
                    ui.horizontal(|ui| {
                        let busy = self.tpl_rx.is_some();
                        if ui.add_enabled(!busy, |ui: &mut egui::Ui| kit::btn(ui, p, "import", t("Nhập từ tệp…"))).on_hover_text(t("Nhập bộ cột từ tệp JSON (bộ trùng tên được thêm với tên mới)")).clicked() {
                            self.import_templates(ui.ctx());
                        }
                        let can = !busy && (!self.saved.sets.is_empty() || !self.saved.current.columns.is_empty());
                        if ui.add_enabled(can, |ui: &mut egui::Ui| kit::btn(ui, p, "export", t("Xuất ra tệp…"))).on_hover_text(t("Lưu các bộ cột (hoặc các cột hiện tại) ra tệp JSON để dùng ở máy khác")).clicked() {
                            self.export_templates(ui.ctx());
                        }
                    });
                })
                .is_some();
                // A delete armed in the menu is not still armed the next time it opens.
                if !open {
                    self.confirm_set = None;
                }
                if self.keep
                    && kit::btn(ui, p, "alert", lab(t("Chưa lưu cài đặt")))
                        .on_hover_text(t("Tệp cài đặt native-tb-fake.json bị hỏng hoặc không đọc được nên được giữ nguyên, thay đổi lúc này không được lưu. Bấm để ghi đè tệp bằng cài đặt hiện tại."))
                        .clicked()
                {
                    self.keep = false;
                    self.last_saved = None;
                    self.failed = None;
                }
                if self.undo.is_some() && kit::btn(ui, p, "history", lab(t("Hoàn tác"))).on_hover_text(t("Khôi phục các cột trước lần thay / xoá gần nhất (Ctrl+Z)")).clicked() {
                    self.undo(&ctx);
                }
                // In a narrow window the region is next to the columns it is about.
                if !narrow {
                    kit::tb_sep(ui, p);
                    self.region_seg(ui, p);
                }
                if tight {
                    if run_btn(ui) {
                        self.start(&ctx);
                    }
                    shortcuts_btn(ui, p);
                    ui.end_row();
                    ui.set_row_height(30.0);
                }
                if !tight && ui.available_size_before_wrap().x >= 13.0 + 8.0 + run_w {
                    kit::tb_sep(ui, p);
                }
                if !tight {
                    keep_together(ui, run_w);
                }
                cap_for(ui, p, t("Số dòng"), 86.0);
                ui.add_sized([86.0, 30.0], egui::DragValue::new(&mut self.saved.current.rows).range(1..=MAX_ROWS).speed(10.0))
                    .on_hover_text(t("Từ 1 đến 100.000 dòng"));
                cap_for(ui, p, t("Hạt"), 96.0);
                let r = field(ui, &mut self.seed_text, 96.0, t("số hoặc chữ"))
                    .on_hover_text(t("Cùng hạt và cùng các cột cho ra đúng dữ liệu ấy. Nhập số hoặc một từ bất kỳ."));
                if r.changed() {
                    if let Some(s) = seed_from_text(&self.seed_text) {
                        self.seed = s;
                    }
                    self.saved.current.seed = self.seed_text.trim().to_string();
                }
                if kit::btn(ui, p, "refresh", "").on_hover_text(t("Hạt ngẫu nhiên mới rồi tạo lại")).clicked() {
                    self.new_seed(&ctx);
                }
                if !tight {
                    if run_btn(ui) {
                        self.start(&ctx);
                    }
                    shortcuts_btn(ui, p);
                }
            });
        });
        bar.response.rect.bottom()
    }

    /// The options of the chosen format (SQL, CSV), in a row of their own.
    fn format_options(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let o = &mut self.saved.current.out;
        if !matches!(o.format, Format::Sql | Format::Csv) {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
            if o.format == Format::Sql {
                cap_for(ui, p, t("Bảng"), 120.0);
                field(ui, &mut o.table, 120.0, "data").on_hover_text(t("Tên bảng, có thể kèm schema (public.users); để trống là data"));
                kit::seg(ui, p, &mut o.dialect, &[(Dialect::MySql, "MySQL"), (Dialect::Postgres, "PostgreSQL"), (Dialect::Sqlite, "SQLite"), (Dialect::SqlServer, "SQL Server")]);
                ui.checkbox(&mut o.create_table, t("Kèm CREATE TABLE"));
            } else {
                let w = seg_w(ui, &[",", ";", "Tab"]);
                cap_for(ui, p, t("Phân cách"), w);
                kit::seg(ui, p, &mut o.delim, &[(Delim::Comma, ","), (Delim::Semicolon, ";"), (Delim::Tab, "Tab")]);
                ui.checkbox(&mut o.bom, t("BOM cho Excel")).on_hover_text(t("Thêm dấu BOM UTF-8 vào tệp đã lưu để Excel đọc đúng tiếng Việt"));
            }
        });
    }

    // ---------- columns ----------

    fn columns_ui(&mut self, ui: &mut egui::Ui, p: &Palette) {
        if self.saved.current.columns.is_empty() {
            kit::empty_state(ui, p, "table", RichText::new(t("Chưa có cột nào")).size(15.0).color(p.fg), t("Thêm cột rồi chọn kiểu, hoặc bắt đầu từ một mẫu có sẵn."), |ui| {
                kit::centered_row(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if kit::btn(ui, p, "plus", t("Thêm cột")).clicked() {
                        self.saved.current.columns.push(Column::new("name", Kind::NameVi));
                        self.focus_col = Some(0);
                    }
                    for i in 0..PRESETS {
                        let (label, cols, table) = preset(i);
                        if kit::btn(ui, p, "", label).clicked() {
                            self.load_columns(cols, Some(table), None);
                        }
                    }
                });
                ui.add_space(6.0);
                if kit::btn(ui, p, "import", t("Từ CREATE TABLE, JSON, CSV…")).clicked() {
                    self.open_paste();
                }
            });
            return;
        }
        let errors: Vec<(usize, String)> = compile_in(&self.saved.current.columns, self.saved.current.locale).err().unwrap_or_default();
        let seed = self.seed;
        egui::ScrollArea::vertical().id_salt("tb-fake-cols").auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let n = self.saved.current.columns.len();
                // Every card gets the same width, taken before any is drawn: content too wide for
                // one card would widen the list, and every card after it. Less 8 px padding and
                // 1 px border on both sides.
                let card_w = (ui.available_width() - 18.0).max(120.0);
                let mut action: Option<(usize, i8)> = None; // -1 up, 1 down, 0 delete, 2 duplicate
                for i in 0..n {
                    let errs: Vec<&str> = errors.iter().filter(|e| e.0 == i).map(|e| e.1.as_str()).collect();
                    let stroke = if errs.is_empty() { p.border } else { err_color(p) };
                    egui::Frame::new().fill(p.bg2).stroke(Stroke::new(1.0, stroke)).corner_radius(8).inner_margin(egui::Margin::same(8)).show(ui, |ui| {
                        ui.set_width(card_w);
                        if let Some(a) = self.column_card(ui, p, i, n, seed, &errs) {
                            action = Some((i, a));
                        }
                    });
                    ui.add_space(6.0);
                }
                if matches!(action, Some((_, 0))) {
                    self.snapshot();
                }
                if let Some((i, a)) = action {
                    let cols = &mut self.saved.current.columns;
                    match a {
                        -1 if i > 0 => cols.swap(i, i - 1),
                        1 if i + 1 < cols.len() => cols.swap(i, i + 1),
                        0 => {
                            let c = cols.remove(i);
                            let name = if c.name.trim().is_empty() { tf(format!("cột {}", i + 1)) } else { c.name.trim().to_string() };
                            kit::toast(ui.ctx(), kit::Kind::Info, tf(format!("Đã xoá cột \"{}\" — Ctrl+Z để hoàn tác", name)));
                        }
                        2 => {
                            let mut c = cols[i].clone();
                            c.name = free_name(cols, c.name.trim());
                            cols.insert(i + 1, c);
                        }
                        _ => {}
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if kit::btn(ui, p, "plus", t("Thêm cột")).clicked() {
                        let cols = &mut self.saved.current.columns;
                        let name = free_name(cols, "column");
                        cols.push(Column::new(&name, Kind::NameVi));
                        self.focus_col = Some(cols.len() - 1);
                    }
                    if kit::btn(ui, p, "import", t("Từ CREATE TABLE, JSON, CSV…")).clicked() {
                        self.open_paste();
                    }
                    let now = ui.input(|i| i.time);
                    let armed = self.confirm_clear.is_some();
                    let label = if armed { t("Bấm lần nữa để xoá hết") } else { t("Xoá hết") };
                    let r = kit::btn(ui, p, "trash", label);
                    if armed {
                        ui.painter().rect_stroke(r.rect, 7.0, Stroke::new(1.5, err_color(p)), egui::StrokeKind::Inside);
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(CONFIRM_SECS));
                    }
                    if r.on_hover_text(t("Xoá mọi cột (bấm hai lần)")).clicked() {
                        if armed {
                            self.snapshot();
                            self.saved.current.columns.clear();
                            self.confirm_clear = None;
                        } else {
                            self.confirm_clear = Some(now);
                        }
                    }
                });
            });
        });
    }

    /// One column's card; returns an action for the list (see `columns_ui`).
    fn column_card(&mut self, ui: &mut egui::Ui, p: &Palette, i: usize, n: usize, seed: u64, errs: &[&str]) -> Option<i8> {
        let mut action = None;
        let focus = self.focus_col == Some(i);
        if focus {
            self.focus_col = None;
        }
        let email_en = self.saved.current.columns.iter().find(|c| matches!(c.kind, Kind::NameVi | Kind::NameEn)).is_some_and(|c| c.kind == Kind::NameEn);
        let loc = self.saved.current.locale;
        // A template needs the rest of its row: its sample is row 1 of the whole set (no nulls).
        let tpl_sample = (self.saved.current.columns[i].kind == Kind::Template)
            .then(|| compile_in(&self.saved.current.columns, loc).ok())
            .flatten()
            .map(|mut spec| {
                spec.nulls.iter_mut().for_each(|n| *n = 0);
                row_values(&spec, seed, 0).get(i).and_then(Val::text).unwrap_or_default()
            });
        let c = &mut self.saved.current.columns[i];
        // The row: number, name, type, then four icon buttons (24 px, 2 px apart), 6 px between.
        // A card too narrow for all of it puts the type in front of the parameters, instead of
        // pushing the buttons past the card's right edge (the 380 px wide-layout pane did).
        const TOOLS_W: f32 = 4.0 * 24.0 + 3.0 * 2.0;
        let num_w = if n >= 100 { 22.0 } else if n >= 10 { 15.0 } else { 8.0 };
        let (name_w, kind_w, narrow) = card_widths(ui.available_width() - num_w - TOOLS_W - 2.0 * 6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            // A fixed width, so the names of columns 9 and 10 start at the same x.
            let (nr, resp) = ui.allocate_exact_size(egui::vec2(num_w, 30.0), egui::Sense::hover());
            ui.painter().text(nr.left_center(), egui::Align2::LEFT_CENTER, i + 1, egui::FontId::proportional(11.5), p.fg3);
            resp.on_hover_text(t("Thứ tự cột"));
            let r = field(ui, &mut c.name, name_w, t("tên_cột"));
            if focus {
                r.request_focus();
                // A column just added (or picked in the preview) may be out of view.
                r.scroll_to_me(Some(egui::Align::Center));
            }
            if !narrow {
                kind_combo(ui, p, c, i, loc, kind_w);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if kit::icon_btn(ui, p, "trash", t("Xoá cột")).clicked() {
                    action = Some(0);
                }
                if kit::icon_btn(ui, p, "copy", t("Nhân đôi cột")).clicked() {
                    action = Some(2);
                }
                // Both arrows keep their place on the first and last card, so the cards line up.
                if move_btn(ui, p, "arrow-down", t("Chuyển xuống"), t("Cột đã ở cuối"), i + 1 < n) {
                    action = Some(1);
                }
                if move_btn(ui, p, "arrow-up", t("Chuyển lên"), t("Cột đã ở đầu"), i > 0) {
                    action = Some(-1);
                }
            });
        });
        // The rest starts under the name, not under the number.
        egui::Frame::new().inner_margin(egui::Margin { left: (num_w + 6.0) as i8, ..egui::Margin::ZERO }).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                if narrow {
                    kind_combo(ui, p, c, i, loc, kind_w);
                }
                params_ui(ui, p, c, i, loc);
                let need = text_w(ui, t("Rỗng"), egui::FontId::proportional(12.0)) + 6.0 + 62.0;
                keep_together(ui, need + 8.0);
                // At the right edge, under the buttons, so it is in one line down the cards.
                if ui.cursor().left() > ui.max_rect().left() + 0.5 {
                    ui.add_space((ui.available_size_before_wrap().x - need - 1.0).max(0.0));
                }
                cap(ui, p, t("Rỗng"));
                ui.add_sized([62.0, 30.0], egui::DragValue::new(&mut c.nulls).range(0..=100).suffix(" %")).on_hover_text(t("Tỉ lệ ô để trống (null)"));
            });
            if errs.is_empty() {
                // A live sample of the column, from the current seed.
                if let Ok(g) = compile_kind_in(c, loc) {
                    let mut rng = Rng::new(lane_seed(seed, 0, i as u64));
                    let mut pr = Rng::new(lane_seed(seed, 0, u64::MAX));
                    let who = person(&mut pr);
                    let v = tpl_sample.unwrap_or_else(|| gen_value(&g, &mut rng, 0, &who, email_en).text().unwrap_or_default());
                    // A line of text, not a row of 30 px controls.
                    ui.spacing_mut().interact_size.y = 18.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(t("VD:")).size(12.0).color(p.fg3));
                        // Cut to what is left after the caption, whose width depends on the language.
                        let s = kit::elide(ui, &v, ui.available_width() - 2.0, 12.0);
                        let cut = s != v;
                        let r = ui.add(egui::Label::new(RichText::new(s).size(12.0).color(p.fg2)).wrap_mode(egui::TextWrapMode::Extend));
                        if cut {
                            r.on_hover_text(v);
                        }
                    });
                }
            } else {
                for e in errs {
                    ui.label(RichText::new(*e).size(12.0).color(err_color(p)));
                }
            }
        });
        action
    }

    // ---------- output ----------

    /// The wrong columns, one entry each: its index, name (or "column 3") and first problem.
    fn problems(&self) -> Vec<(usize, String, String)> {
        let cols = &self.saved.current.columns;
        let mut list: Vec<(usize, String, String)> = Vec::new();
        for (i, e) in compile_in(cols, self.saved.current.locale).err().unwrap_or_default() {
            // No columns at all is one error without a column.
            let Some(c) = cols.get(i) else { continue };
            if list.last().is_none_or(|l| l.0 != i) {
                let name = c.name.trim();
                list.push((i, if name.is_empty() { tf(format!("cột {}", i + 1)) } else { name.to_string() }, e));
            }
        }
        list
    }

    /// Copy and save, in a right-to-left row; `icons`: without their labels.
    fn out_buttons(&mut self, ui: &mut egui::Ui, p: &Palette, stale: bool, icons: bool) {
        let ctx = ui.ctx().clone();
        let has = self.out.is_some();
        let saving = self.save_rx.is_some();
        // A big run does not follow edits by itself: say the output is the old one.
        let old = if stale { t("Kết quả này làm từ các cột trước khi đổi; bấm Tạo dữ liệu để cập nhật") } else { "" };
        let tip = |s: &str| if old.is_empty() { s.to_string() } else { format!("{s}\n{old}") };
        let label = |s: &'static str| if icons { "" } else { s };
        let mut save = ui.add_enabled(has && !saving, |ui: &mut egui::Ui| kit::btn(ui, p, "save", label(t("Lưu tệp…")))).on_hover_text(tip(&format!("{} (Ctrl+S)", t("Lưu toàn bộ kết quả ra tệp"))));
        if !has {
            save = save.on_disabled_hover_text(t("Chưa có dữ liệu"));
        }
        if save.clicked() {
            self.save_file(&ctx);
        }
        let copy = ui.add_enabled(has, |ui: &mut egui::Ui| kit::btn(ui, p, "copy", label(t("Sao chép"))));
        if copy.on_hover_text(tip(&format!("{} (Ctrl+Shift+C)", t("Chép toàn bộ kết quả vào bộ nhớ tạm")))).on_disabled_hover_text(t("Chưa có dữ liệu")).clicked() {
            self.copy(&ctx);
        }
    }

    fn view_seg(&mut self, ui: &mut egui::Ui, p: &Palette) {
        kit::seg(ui, p, &mut self.view, &[(View::Table, t("Xem trước")), (View::Text, t("Văn bản"))]);
    }

    /// The size of the result and whether it is behind the columns, in what is left of a row.
    fn out_info(&self, ui: &mut egui::Ui, p: &Palette, stale: bool) {
        if stale {
            kit::badge(ui, p, t("Cột đã đổi")).on_hover_text(t("Bấm Tạo dữ liệu (Ctrl+Enter) để tạo lại"));
        }
        if let Some(o) = &self.out {
            let info = tf(format!("{} dòng · {} · {} ms · hạt {}", o.rows, human_size(o.text.len()), o.millis, o.seed));
            let short = kit::elide(ui, &info, ui.available_width() - 2.0, 12.0);
            let r = ui.add(egui::Label::new(RichText::new(&short).size(12.0).color(p.fg2)).wrap_mode(egui::TextWrapMode::Extend));
            if short != info {
                r.on_hover_text(info);
            }
        }
    }

    /// `narrow`: this pane has the window to itself, and the columns / result switch is in it.
    fn output_ui(&mut self, ui: &mut egui::Ui, p: &Palette, narrow: bool) {
        let ctx = ui.ctx().clone();
        let stale = self.out.is_some() && self.out_key != self.key() && self.job.is_none();
        let problems = self.problems();
        let head = egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: 8, bottom: 8 }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            let formats = [(Format::Json, "JSON"), (Format::Ndjson, "NDJSON"), (Format::Csv, "CSV"), (Format::Sql, "SQL"), (Format::Markdown, "Markdown")];
            let avail = ui.available_width();
            let body = egui::FontId::proportional(13.0);
            let full_w = text_w(ui, t("Sao chép"), body.clone()) + text_w(ui, t("Lưu tệp…"), body) + 2.0 * 46.0 + 8.0;
            // A narrow window saves two rows: both switches and the buttons share the first one,
            // the format and the result's size the second. When even icons leave no room for the
            // view switch, it keeps a row of its own with the size.
            let cols = tf(format!("Cột ({})", self.saved.current.columns.len()));
            let pane_w = seg_w(ui, &[cols.as_str(), t("Kết quả")]);
            let view_w = seg_w(ui, &[t("Xem trước"), t("Văn bản")]);
            let view_up = narrow && avail >= pane_w + 8.0 + view_w + 16.0 + 68.0;
            let first_w = if !narrow { seg_w(ui, &formats.map(|f| f.1)) } else if view_up { pane_w + 8.0 + view_w } else { pane_w };
            // Copy and save on the right, icons alone when their labels do not fit.
            let icons = avail < first_w + 16.0 + full_w;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let left = ui.available_width() - 16.0 - if icons { 68.0 } else { full_w };
                ui.allocate_ui_with_layout(egui::vec2(left.max(60.0), 30.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if narrow {
                        self.pane_seg(ui, p);
                        if view_up {
                            self.view_seg(ui, p);
                        }
                    } else {
                        kit::seg(ui, p, &mut self.saved.current.out.format, &formats);
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.out_buttons(ui, p, stale, icons));
            });
            if narrow {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    kit::seg(ui, p, &mut self.saved.current.out.format, &formats);
                    if view_up {
                        self.out_info(ui, p, stale && problems.is_empty());
                    }
                });
            }
            // The options last: the view switch keeps its place when the format changes.
            if !view_up {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    self.view_seg(ui, p);
                    self.out_info(ui, p, stale && problems.is_empty());
                });
            }
            self.format_options(ui, p);
            // The result below is from before a column went wrong: say which, and go there.
            if self.out.is_some() && !problems.is_empty() {
                self.problem_row(ui, p, &problems);
            }
            if let Some(j) = &self.job {
                if j.total as u32 >= SHOW_PROGRESS {
                    let done = j.progress.load(Ordering::Relaxed);
                    let frac = done as f32 / j.total.max(1) as f32;
                    ui.add_space(4.0);
                    let mut cancel = false;
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(14.0).color(p.accent));
                        ui.label(RichText::new(tf(format!("Đang tạo {} / {} dòng", done, j.total))).size(12.0).color(p.fg2));
                        cancel = kit::btn(ui, p, "stop", t("Huỷ")).clicked();
                    });
                    ui.add(egui::ProgressBar::new(frac).desired_height(6.0).fill(p.accent));
                    if cancel {
                        j.cancel.store(true, Ordering::Relaxed);
                    }
                }
            }
        });
        ui.painter().hline(ui.max_rect().x_range(), head.response.rect.bottom() + 0.5, Stroke::new(1.0, p.border));
        let Some(o) = self.out.clone() else {
            if self.job.is_some() {
                kit::loading(ui, p, t("Đang tạo dữ liệu…"));
            } else if !problems.is_empty() {
                self.problem_list(ui, p, &problems);
            } else if self.saved.current.columns.is_empty() {
                kit::empty_state(ui, p, "table", RichText::new(t("Chưa có dữ liệu")).size(15.0).color(p.fg), t("Thêm cột rồi chọn kiểu, hoặc bắt đầu từ một mẫu có sẵn."), |_| {});
            } else {
                kit::empty_state(ui, p, "table", RichText::new(t("Chưa có dữ liệu")).size(15.0).color(p.fg), t("Bấm Tạo dữ liệu (Ctrl+Enter) để xem kết quả."), |ui| {
                    if kit::primary_btn(ui, p, "", t("Tạo dữ liệu")).clicked() {
                        self.start(&ctx);
                    }
                });
            }
            return;
        };
        match self.view {
            View::Table => {
                let ppp = ctx.pixels_per_point();
                if !self.grid.as_ref().is_some_and(|(g, s, _)| Arc::ptr_eq(g, &o) && *s == ppp) {
                    self.grid = Some((o.clone(), ppp, Grid::new(ui, &o)));
                }
                let picked = self.grid.as_ref().and_then(|(_, _, g)| table_ui(ui, p, &o, g));
                if let Some(h) = picked {
                    // To the column's card (the result may be older than the columns).
                    if let Some(i) = self.saved.current.columns.iter().position(|c| c.name.trim() == h) {
                        self.go_to(&ctx, i);
                    } else {
                        kit::toast(&ctx, kit::Kind::Info, t("Cột này không còn trong danh sách"));
                    }
                }
            }
            View::Text => {
                if o.lines > TEXT_LINES {
                    let note = tf(format!("Đang hiện {} / {} dòng văn bản. Sao chép hoặc Lưu tệp để lấy đủ.", TEXT_LINES, o.lines));
                    note_line(ui, p, &note);
                }
                let lang = match o.format {
                    Format::Json | Format::Ndjson => syntax::Lang::Json,
                    Format::Sql => syntax::Lang::Sql,
                    Format::Markdown => syntax::Lang::Markdown,
                    Format::Csv if self.saved.current.out.delim == Delim::Tab => syntax::Lang::Tsv,
                    Format::Csv => syntax::Lang::Csv,
                };
                let hl = &mut self.hl;
                egui::ScrollArea::both().id_salt("tb-fake-text").auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(egui::Margin { left: 12, right: 12, top: if o.lines > TEXT_LINES { 2 } else { 10 }, bottom: 12 }).show(ui, |ui| {
                        let mut s = o.head.as_str();
                        let font = egui::TextStyle::Monospace.resolve(ui.style());
                        // One record a line, scrolled sideways: wrapped, the records run together.
                        let mut lay = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                            let mut job = hl.get(text.as_str(), lang, p.dark, p.fg, &font);
                            job.wrap.max_width = f32::INFINITY;
                            ui.fonts_mut(|f| f.layout_job(job))
                        };
                        // No frame: a box wider than the pane showed only two of its sides.
                        ui.add(egui::TextEdit::multiline(&mut s).code_editor().frame(egui::Frame::NONE).desired_width(f32::INFINITY).desired_rows(4).layouter(&mut lay));
                    });
                });
            }
        }
    }
}

impl State {
    /// One line over an old result: how many columns are wrong, one of them, and a button that
    /// goes to it (the next one at each press).
    fn problem_row(&mut self, ui: &mut egui::Ui, p: &Palette, problems: &[(usize, String, String)]) {
        let at = self.err_at % problems.len().max(1);
        let Some((i, name, why)) = problems.get(at) else { return };
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if kit::btn(ui, p, "", t("Tới cột lỗi")).clicked() {
                    self.err_at = at + 1;
                    self.go_to(ui.ctx(), *i);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
                    crate::icons::paint(ui, r, "alert", 16.0, err_color(p));
                    let text = format!("{} · {}: {}", tf(format!("{} cột cần sửa", problems.len())), name, why);
                    let short = kit::elide(ui, &text, ui.available_width() - 2.0, 12.0);
                    let r = ui.add(egui::Label::new(RichText::new(&short).size(12.0).color(err_color(p))).wrap_mode(egui::TextWrapMode::Extend));
                    if short != text {
                        r.on_hover_text(text);
                    }
                });
            });
        });
    }

    /// In place of a result: the wrong columns, each a button that goes to it.
    fn problem_list(&mut self, ui: &mut egui::Ui, p: &Palette, problems: &[(usize, String, String)]) {
        // `empty_state` starts 28 % down and takes about 140 px to its text; a button is 36 px.
        let fit = ((ui.available_height() * 0.72 - 150.0) / 36.0).max(1.0) as usize;
        // The last line is for "and n more" when they do not all fit.
        let show = if problems.len() <= fit { problems.len() } else { fit.saturating_sub(1).max(1) };
        let title = tf(format!("{} cột cần sửa", problems.len()));
        kit::empty_state(ui, p, "alert", RichText::new(title).size(15.0).color(p.fg), t("Bấm vào một cột để tới chỗ cần sửa."), |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            // 24 px of padding in the button, 12 px free on both sides.
            let room = (ui.available_width() - 48.0).clamp(60.0, 420.0);
            for (i, name, why) in &problems[..show] {
                // A column without a name is told by its number alone, not "3. column 3".
                let nameless = self.saved.current.columns.get(*i).is_none_or(|c| c.name.trim().is_empty());
                let text = if nameless { format!("{}. {}", i + 1, why) } else { format!("{}. {}: {}", i + 1, name, why) };
                let short = kit::elide(ui, &text, room, 13.0);
                let r = kit::btn(ui, p, "", &short);
                let r = if short != text { r.on_hover_text(text) } else { r };
                if r.clicked() {
                    self.go_to(ui.ctx(), *i);
                }
            }
            if show < problems.len() {
                ui.label(RichText::new(tf(format!("và {} cột khác", problems.len() - show))).size(12.0).color(p.fg3));
            }
        });
    }
}

/// The width of a small `kit::seg` with these labels (12.5 px semibold, 22 px padding a cell, 3 px
/// around).
fn seg_w(ui: &egui::Ui, labels: &[&str]) -> f32 {
    labels.iter().map(|s| text_w(ui, s, egui::FontId::new(12.5, crate::theme::semibold())) + 22.0).sum::<f32>() + 6.0
}

/// The name and type widths of a column card with `room` for the two (the 6 px between them
/// included), and whether the type goes to the next row, the name taking all the room.
fn card_widths(room: f32) -> (f32, f32, bool) {
    // About half each, 190 px being enough for the longest type name.
    let kind = (room * 0.58).clamp(150.0, 190.0);
    let name = room - 6.0 - kind;
    if name < 110.0 {
        (room.max(60.0), 180.0, true)
    } else {
        (name, kind, false)
    }
}

/// A move-up / move-down button; where the column cannot go it is greyed and says why.
fn move_btn(ui: &mut egui::Ui, p: &Palette, icon: &str, tip: &str, why: &str, can: bool) -> bool {
    if can {
        return kit::icon_btn(ui, p, icon, tip).clicked();
    }
    let (rect, resp) = ui.allocate_exact_size(egui::Vec2::splat(24.0), egui::Sense::hover());
    crate::icons::paint(ui, rect, icon, 16.0, kit::disabled_fg(p).gamma_multiply(0.6));
    resp.on_hover_text(why);
    false
}

/// The type picker of a column, grouped; a new type puts the parameters back to its defaults.
fn kind_combo(ui: &mut egui::Ui, p: &Palette, c: &mut Column, i: usize, loc: Locale, w: f32) {
    let before = c.kind;
    let (text, full) = combo_text(ui, c.kind.label_in(loc), w);
    let r = egui::ComboBox::from_id_salt(("tb-fake-kind", i)).width(w).height(440.0).selected_text(text).show_ui(ui, |ui| {
        for (gi, (group, kinds)) in Kind::GROUPS.iter().enumerate() {
            if gi > 0 {
                ui.add_space(4.0);
            }
            ui.label(RichText::new(t(group)).size(11.0).color(p.fg3));
            for k in *kinds {
                ui.selectable_value(&mut c.kind, *k, k.label_in(loc));
            }
        }
    });
    if let Some(full) = full {
        r.response.on_hover_text(full);
    }
    if c.kind != before {
        c.reset_params();
    }
}

/// The width of a list / pattern field: what is left of the row less the "empty" percentage after
/// it (about 120 px), or the same of a fresh row when that is too little.
fn list_w(ui: &egui::Ui) -> f32 {
    let left = ui.available_size_before_wrap().x - 120.0;
    if left >= 140.0 { left } else { (ui.available_width() - 120.0).max(140.0) }
}

/// The parameters of a column, by kind.
fn params_ui(ui: &mut egui::Ui, p: &Palette, c: &mut Column, i: usize, loc: Locale) {
    let en = loc == Locale::En;
    match c.kind {
        Kind::NameVi => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &[t("Họ và tên"), t("Chỉ tên"), t("Chỉ họ")], 110.0);
        }
        Kind::NameEn => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &[t("Họ và tên"), t("Tên riêng"), t("Họ")], 110.0);
        }
        Kind::Email => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &["example.com", "example.org", t("Cả hai")], 126.0);
            ui.checkbox(&mut c.unique, t("Không trùng")).on_hover_text(t("Thêm số thứ tự dòng vào email để mọi email đều khác nhau"));
        }
        Kind::PhoneVn if en => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &["(212) 555-0147", "212-555-0147", "+1 212 555 0147"], 150.0);
        }
        Kind::PhoneVn => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &["0912345678", "0912 345 678", "+84 912 345 678"], 150.0);
        }
        Kind::AddressVn if en => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &[t("Đầy đủ"), t("Số nhà, đường"), t("Thành phố"), t("Bang"), t("Mã ZIP")], 140.0);
        }
        Kind::AddressVn => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &[t("Đầy đủ"), t("Số nhà, đường"), t("Phường / xã"), t("Quận / huyện"), t("Tỉnh / thành phố")], 140.0);
        }
        Kind::Int => {
            cap_for(ui, p, t("Từ"), 90.0);
            field(ui, &mut c.min, 90.0, "1");
            cap_for(ui, p, t("đến"), 90.0);
            field(ui, &mut c.max, 90.0, "1000");
            step_field(ui, p, c);
        }
        Kind::Decimal => {
            cap_for(ui, p, t("Từ"), 80.0);
            field(ui, &mut c.min, 80.0, "0");
            cap_for(ui, p, t("đến"), 80.0);
            field(ui, &mut c.max, 80.0, "1000");
            cap_for(ui, p, t("Số lẻ"), 44.0);
            ui.add_sized([44.0, 30.0], egui::DragValue::new(&mut c.decimals).range(0..=6));
            step_field(ui, p, c);
        }
        Kind::Product => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &[t("Tên sản phẩm"), t("Danh mục")], 140.0);
            hint(ui, p, t("Tên và danh mục cùng dòng khớp nhau"));
        }
        Kind::Seq => {
            cap_for(ui, p, t("Bắt đầu"), 80.0);
            field(ui, &mut c.min, 80.0, "1");
            cap_for(ui, p, t("Bước"), 60.0);
            field(ui, &mut c.max, 60.0, "1");
        }
        Kind::Bool => {
            cap_for(ui, p, t("Tỉ lệ đúng"), 62.0);
            ui.add_sized([62.0, 30.0], egui::DragValue::new(&mut c.option).range(0..=100).suffix(" %"));
        }
        Kind::Date => {
            cap_for(ui, p, t("Từ"), 100.0);
            field(ui, &mut c.min, 100.0, "YYYY-MM-DD");
            cap_for(ui, p, t("đến"), 100.0);
            field(ui, &mut c.max, 100.0, "YYYY-MM-DD");
        }
        Kind::DateTime => {
            cap_for(ui, p, t("Từ"), 130.0);
            field(ui, &mut c.min, 130.0, "YYYY-MM-DD HH:MM");
            cap_for(ui, p, t("đến"), 130.0);
            field(ui, &mut c.max, 130.0, "YYYY-MM-DD HH:MM");
            // Same values as the old ISO checkbox (0 / 1), so saved columns keep their style.
            combo(ui, ("tb-fake-o", i), &mut c.option, &["2024-05-01 13:45:00", "2024-05-01T13:45:00", t("Unix (giây)"), t("Unix (mili giây)")], 178.0);
        }
        Kind::Enum => {
            let w = list_w(ui);
            field(ui, &mut c.list, w, t("giá trị 1, giá trị 2, …")).on_hover_text(t("Các giá trị cách nhau bởi dấu phẩy; lặp lại một giá trị để nó ra nhiều hơn"));
        }
        Kind::Pattern => {
            let w = list_w(ui);
            field(ui, &mut c.list, w, "ORD-####-^^").on_hover_text(t("# chữ số, @ chữ thường, ^ chữ hoa, * chữ hoặc số; \\ giữ nguyên ký tự sau; ký tự khác giữ nguyên"));
        }
        Kind::Template => {
            let w = list_w(ui);
            field(ui, &mut c.list, w, "{full_name} <{email}>").on_hover_text(t("{tên_cột} chèn giá trị cột ấy của cùng dòng, {#} là số thứ tự dòng, {{ và }} viết dấu ngoặc"));
        }
        Kind::Lorem | Kind::LoremVi => {
            cap_for(ui, p, t("Số câu"), 44.0);
            ui.add_sized([44.0, 30.0], egui::DragValue::new(&mut c.option).range(1..=5));
        }
        Kind::Ip => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &["IPv4", t("IPv4 nội bộ"), "IPv6"], 120.0);
        }
        Kind::Gender => {
            combo(ui, ("tb-fake-o", i), &mut c.option, &["Nam / Nữ", "male / female", "M / F"], 130.0);
            hint(ui, p, t("Khớp với tên cùng dòng"));
        }
        Kind::Username => {
            ui.checkbox(&mut c.unique, t("Không trùng")).on_hover_text(t("Thêm số thứ tự dòng vào tên để mọi tên đều khác nhau"));
        }
        Kind::Color => {
            ui.checkbox(&mut c.unique, t("Chữ hoa"));
        }
        Kind::Company | Kind::Uuid | Kind::Url => {
            let help = match c.kind {
                Kind::Company if en => t("Tên công ty kiểu Mỹ (hư cấu)"),
                Kind::Company => t("Tên công ty Việt Nam"),
                Kind::Uuid => t("UUID phiên bản 4"),
                _ => t("Chỉ dùng tên miền example.com / .org / .net"),
            };
            hint(ui, p, help);
        }
    }
}

/// The "multiple of" field of a number column.
fn step_field(ui: &mut egui::Ui, p: &Palette, c: &mut Column) {
    cap_for(ui, p, t("Bội số"), 64.0);
    field(ui, &mut c.step, 64.0, "1").on_hover_text(t("Chỉ lấy bội số của số này, ví dụ 1000 cho giá tiền đồng; để trống là số bất kỳ"));
}

/// The keyboard icon at the end of the toolbar: the page's shortcuts on hover.
fn shortcuts_btn(ui: &mut egui::Ui, p: &Palette) {
    kit::icon_btn(ui, p, "keyboard", "").on_hover_ui(|ui| {
        ui.label(RichText::new(t("Phím tắt")).strong());
        for (k, what) in [("Ctrl+Enter", t("Tạo dữ liệu")), ("Ctrl+S", t("Lưu tệp…")), ("Ctrl+Shift+C", t("Sao chép")), ("Ctrl+Z", t("Khôi phục các cột vừa thay / xoá"))] {
            ui.horizontal(|ui| {
                ui.label(RichText::new(k).monospace().color(p.accent));
                ui.label(what);
            });
        }
    });
}

/// A saved set in the menu, `w` wide: its name, and on the right its size or, once its delete
/// button was pressed, what a second press does.
fn set_row(ui: &mut egui::Ui, p: &Palette, s: &NamedSet, w: f32, armed: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 30.0), egui::Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 6.0, p.bg3);
    }
    kit::focus_ring(ui, p, &resp, rect, 6.0);
    let (side, color) = if armed { (t("Bấm lần nữa để xoá").to_string(), err_color(p)) } else { (tf(format!("{} cột", s.columns.len())), p.fg2) };
    let side_w = text_w(ui, &side, egui::FontId::proportional(12.0));
    ui.painter().text(rect.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, side, egui::FontId::proportional(12.0), color);
    let short = kit::elide(ui, &s.name, w - side_w - 28.0, 13.0);
    ui.painter().text(rect.left_center() + egui::vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, &short, egui::FontId::proportional(13.0), p.fg);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, s.name.as_str()));
    if short != s.name { resp.on_hover_text(s.name.as_str()) } else { resp }
}

/// A note among a card's controls, moved to the next row whole rather than broken over two.
fn hint(ui: &mut egui::Ui, p: &Palette, s: &str) {
    let w = text_w(ui, s, egui::FontId::proportional(12.0));
    keep_together(ui, w);
    ui.label(RichText::new(s).size(12.0).color(p.fg3));
}

/// A preview row as one tab-separated line, to paste into a spreadsheet: null is an empty cell,
/// tabs and line breaks inside a value become spaces.
pub fn row_tsv(row: &[Option<String>]) -> String {
    row.iter().map(|c| c.as_deref().unwrap_or("").replace(['\t', '\n', '\r'], " ")).collect::<Vec<_>>().join("\t")
}

/// Right-click menu of a preview cell: copy its value, or its whole row.
fn cell_menu(resp: egui::Response, value: Option<&str>, row: &[Option<String>], header: &[String]) {
    let resp = resp.on_hover_cursor(egui::CursorIcon::ContextMenu);
    resp.context_menu(|ui| {
        let ctx = ui.ctx().clone();
        if let Some(v) = value {
            if ui.button(t("Sao chép giá trị")).clicked() {
                ctx.copy_text(v.to_string());
                kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép"));
                ui.close();
            }
        }
        if ui.button(t("Sao chép dòng (TSV)")).on_hover_text(t("Các ô cách nhau bởi Tab, dán thẳng vào bảng tính")).clicked() {
            ctx.copy_text(row_tsv(row));
            kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép"));
            ui.close();
        }
        if ui.button(t("Sao chép dòng kèm tiêu đề")).clicked() {
            let head: Vec<Option<String>> = header.iter().map(|h| Some(h.clone())).collect();
            ctx.copy_text(format!("{}\n{}", row_tsv(&head), row_tsv(row)));
            kit::toast(&ctx, kit::Kind::Ok, t("Đã sao chép"));
            ui.close();
        }
    });
}

/// Row height of the preview, the empty space on each side of a cell, its text size and the
/// widest a value gets before it is cut.
const ROW_H: f32 = 28.0;
const CELL_PAD: f32 = 8.0;
const CELL_SIZE: f32 = 12.5;
const CELL_MAX: f32 = 240.0;

/// The preview, measured once per result: cut texts (None: the whole value fits) and column
/// widths, the row numbers first.
struct Grid {
    heads: Vec<String>,
    cells: Vec<Vec<Option<String>>>,
    widths: Vec<f32>,
}

impl Grid {
    fn new(ui: &egui::Ui, o: &Generated) -> Self {
        let font = egui::FontId::proportional(CELL_SIZE);
        let heads: Vec<String> = o.headers.iter().map(|h| kit::elide(ui, h, CELL_MAX, CELL_SIZE)).collect();
        let mut widths = vec![text_w(ui, &o.preview.len().to_string(), font.clone()).max(16.0) + 2.0 * CELL_PAD];
        widths.extend(heads.iter().map(|h| text_w(ui, h, font.clone()) + 2.0 * CELL_PAD));
        let null_w = text_w(ui, "null", font.clone());
        let mut cells = Vec::with_capacity(o.preview.len());
        for row in &o.preview {
            let mut line = Vec::with_capacity(row.len());
            for (c, v) in row.iter().enumerate() {
                let short = v.as_ref().map(|v| kit::elide(ui, v, CELL_MAX, CELL_SIZE));
                let w = short.as_ref().map_or(null_w, |s| text_w(ui, s, font.clone()));
                if let Some(cw) = widths.get_mut(c + 1) {
                    *cw = cw.max(w + 2.0 * CELL_PAD);
                }
                line.push(if short == *v { None } else { short });
            }
            cells.push(line);
        }
        Grid { heads, cells, widths }
    }
}

/// The line of small text over the result, cut to the pane (the whole of it on hover).
fn note_line(ui: &mut egui::Ui, p: &Palette, note: &str) {
    let (nr, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
    let short = kit::elide(ui, note, nr.width() - 24.0, 12.0);
    ui.painter().text(nr.left_center() + egui::vec2(12.0, 0.0), egui::Align2::LEFT_CENTER, &short, egui::FontId::proportional(12.0), p.fg3);
    if short != note {
        resp.on_hover_text(note);
    }
}

/// The first rows in a table: a row number, then the columns, numbers to the right; null cells
/// read "null". The header stays while the rows scroll. Right-click a cell to copy it or its row;
/// a click on a header returns its name.
fn table_ui(ui: &mut egui::Ui, p: &Palette, o: &Generated, g: &Grid) -> Option<String> {
    let mut picked = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    let menu = t("Chuột phải vào một ô để sao chép ô hoặc cả dòng");
    let note = if o.rows > o.preview.len() { format!("{} · {}", tf(format!("{} dòng đầu trong {} dòng", o.preview.len(), o.rows)), menu) } else { menu.to_string() };
    note_line(ui, p, &note);
    // The header is drawn after the rows, once this frame's sideways scroll is known.
    let (head, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_H), egui::Sense::hover());
    let font = egui::FontId::proportional(CELL_SIZE);
    // Cell text starts 12 px from the pane's edge, like everything above it.
    let edge = 12.0 - CELL_PAD;
    let total: f32 = g.widths.iter().sum::<f32>() + 2.0 * edge;
    let id = ui.scope_id().with("tb-fake-cell");
    let put = |painter: &egui::Painter, cell: egui::Rect, text: &str, right: bool, color: egui::Color32| {
        if right {
            painter.text(cell.right_center() - egui::vec2(CELL_PAD, 0.0), egui::Align2::RIGHT_CENTER, text, font.clone(), color);
        } else {
            painter.text(cell.left_center() + egui::vec2(CELL_PAD, 0.0), egui::Align2::LEFT_CENTER, text, font.clone(), color);
        }
    };
    let numeric = |c: usize| o.numeric.get(c).copied().unwrap_or(false);
    let out = egui::ScrollArea::both().id_salt("tb-fake-table").auto_shrink([false, false]).show_viewport(ui, |ui, view| {
        let size = egui::vec2(total.max(view.width()), o.preview.len() as f32 * ROW_H + 8.0);
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let painter = ui.painter().clone();
        for (r, row) in o.preview.iter().enumerate() {
            let top = r as f32 * ROW_H;
            if top > view.max.y || top + ROW_H < view.min.y {
                continue;
            }
            let line = egui::Rect::from_min_size(area.min + egui::vec2(0.0, top), egui::vec2(area.width(), ROW_H));
            if r % 2 == 1 {
                painter.rect_filled(line, 0.0, p.bg2);
            }
            let mut x = line.left() + edge;
            for (c, w) in g.widths.iter().enumerate() {
                let cell = egui::Rect::from_min_size(egui::pos2(x, line.top()), egui::vec2(*w, ROW_H));
                x += w;
                if c == 0 {
                    put(&painter, cell, &(r + 1).to_string(), true, p.fg3);
                    continue;
                }
                let Some(value) = row.get(c - 1) else { continue };
                let resp = ui.interact(cell, id.with((r, c)), egui::Sense::click());
                if resp.hovered() || resp.context_menu_opened() {
                    painter.rect_filled(cell, 4.0, p.bg3);
                }
                let cut = g.cells.get(r).and_then(|x| x.get(c - 1)).and_then(|s| s.as_deref());
                let (text, color) = match value {
                    None => ("null", p.fg3),
                    Some(v) => (cut.unwrap_or(v), p.fg),
                };
                put(&painter, cell, text, numeric(c - 1), color);
                let resp = match (cut, value) {
                    (Some(_), Some(v)) => resp.on_hover_text(v.as_str()),
                    _ => resp,
                };
                cell_menu(resp, value.as_deref(), row, &o.headers);
            }
        }
    });
    let painter = ui.painter_at(head);
    painter.rect_filled(head, 0.0, p.panel);
    let mut x = head.left() + edge - out.state.clamped_offset().x;
    for (c, w) in g.widths.iter().enumerate() {
        let cell = egui::Rect::from_min_size(egui::pos2(x, head.top()), egui::vec2(*w, ROW_H));
        x += w;
        if c == 0 {
            put(&painter, cell, "#", true, p.fg3);
            continue;
        }
        let (Some(full), Some(short)) = (o.headers.get(c - 1), g.heads.get(c - 1)) else { continue };
        let seen = cell.intersect(head);
        if seen.width() <= 0.0 {
            continue;
        }
        let resp = ui.interact(seen, id.with(("head", c)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        put(&painter, cell, short, numeric(c - 1), if resp.hovered() { p.accent } else { p.fg2 });
        let tip = t("Bấm để tới cột này trong danh sách");
        let resp = if short != full { resp.on_hover_text(format!("{full}\n{tip}")) } else { resp.on_hover_text(tip) };
        if resp.clicked() {
            picked = Some(full.clone());
        }
    }
    painter.hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, p.border));
    picked
}

// ======================================================================================
// Tests
// ======================================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn spec_of(cols: &[Column]) -> Spec {
        compile(cols).expect("valid columns")
    }

    fn run(cols: &[Column], rows: usize, seed: u64, o: &OutOpts) -> Generated {
        generate(&spec_of(cols), rows, seed, o, MAX_OUT, &AtomicUsize::new(0), &AtomicBool::new(false)).unwrap()
    }

    fn opts(f: Format) -> OutOpts {
        OutOpts { format: f, ..OutOpts::default() }
    }

    #[test]
    fn rng_is_reproducible_and_in_range() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        let mut r = Rng::new(1);
        for _ in 0..10_000 {
            let v = r.range(-3, 3);
            assert!((-3..=3).contains(&v));
            assert!(r.below(5) < 5);
        }
        assert_eq!(r.below(0), 0);
        // The full i64 range does not overflow.
        let _ = r.range(i64::MIN, i64::MAX);
        let mut seen = [false; 7];
        for _ in 0..1000 {
            seen[(r.range(-3, 3) + 3) as usize] = true;
        }
        assert!(seen.iter().all(|s| *s));
    }

    #[test]
    fn seed_text() {
        assert_eq!(seed_from_text(" 42 "), Some(42));
        assert_eq!(seed_from_text(""), None);
        assert_eq!(seed_from_text("demo"), seed_from_text("demo"));
        assert_ne!(seed_from_text("demo"), seed_from_text("demo2"));
        assert!(fresh_seed() < 1_000_000_000);
    }

    #[test]
    fn same_seed_same_output_other_seed_differs() {
        let cols = preset(0).1;
        let a = run(&cols, 200, 99, &opts(Format::Json));
        let b = run(&cols, 200, 99, &opts(Format::Json));
        let c = run(&cols, 200, 100, &opts(Format::Json));
        assert_eq!(a.text, b.text);
        assert_ne!(a.text, c.text);
    }

    #[test]
    fn editing_one_column_leaves_the_others() {
        let mut cols = vec![Column::new("a", Kind::Uuid), Column::new("b", Kind::Int), Column::new("c", Kind::Lorem)];
        let s1 = spec_of(&cols);
        cols[1] = Column::new("b", Kind::Color);
        let s2 = spec_of(&cols);
        for r in 0..20 {
            let x = row_values(&s1, 5, r);
            let y = row_values(&s2, 5, r);
            assert_eq!(x[0], y[0]);
            assert_eq!(x[2], y[2]);
        }
    }

    #[test]
    fn json_parses_and_has_types() {
        let cols = vec![
            Column::new("id", Kind::Seq),
            Column::new("n", Kind::Int).with(|c| {
                c.min = "-5".into();
                c.max = "5".into();
            }),
            Column::new("price", Kind::Decimal),
            Column::new("ok", Kind::Bool),
            Column::new("name", Kind::NameVi),
            Column::new("maybe", Kind::Lorem).with(|c| c.nulls = 100),
        ];
        let g = run(&cols, 30, 1, &opts(Format::Json));
        let v: serde_json::Value = serde_json::from_str(&g.text).unwrap();
        let arr = v.as_array().unwrap();
        assert_eq!(arr.len(), 30);
        assert_eq!(arr[0]["id"], 1);
        assert_eq!(arr[29]["id"], 30);
        let n = arr[3]["n"].as_i64().unwrap();
        assert!((-5..=5).contains(&n));
        assert!(arr[0]["price"].is_number());
        assert!(arr[0]["ok"].is_boolean());
        assert!(arr[0]["name"].as_str().unwrap().split(' ').count() >= 3);
        assert!(arr[0]["maybe"].is_null());
        assert_eq!(g.preview.len(), 30);
        assert_eq!(g.preview[0][5], None);
    }

    #[test]
    fn ndjson_one_object_per_line() {
        let g = run(&preset(1).1, 25, 3, &opts(Format::Ndjson));
        let lines: Vec<&str> = g.text.lines().collect();
        assert_eq!(lines.len(), 25);
        for l in lines {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            assert!(v.is_object());
        }
    }

    #[test]
    fn csv_quotes_and_header() {
        let mut out = String::new();
        csv_field("a,b", ',', &mut out);
        out.push('|');
        csv_field("say \"hi\"", ',', &mut out);
        out.push('|');
        csv_field("plain", ',', &mut out);
        out.push('|');
        csv_field("a;b", ',', &mut out);
        assert_eq!(out, "\"a,b\"|\"say \"\"hi\"\"\"|plain|a;b");
        let cols = vec![Column::new("addr", Kind::AddressVn), Column::new("x", Kind::Int)];
        let g = run(&cols, 5, 2, &opts(Format::Csv));
        let mut lines = g.text.split("\r\n");
        assert_eq!(lines.next(), Some("addr,x"));
        // Full addresses contain commas, so they are quoted.
        assert!(lines.next().unwrap().starts_with('"'));
        assert_eq!(g.text.matches("\r\n").count(), 6);
        let semi = run(&cols, 2, 2, &OutOpts { delim: Delim::Semicolon, ..opts(Format::Csv) });
        assert!(semi.text.starts_with("addr;x\r\n"));
    }

    #[test]
    fn sql_literals_and_batches() {
        let mut s = String::new();
        sql_lit(&Val::Str("O'Brien \\ x".into()), Dialect::MySql, &mut s);
        assert_eq!(s, "'O''Brien \\\\ x'");
        s.clear();
        sql_lit(&Val::Str("O'Brien \\ x".into()), Dialect::Postgres, &mut s);
        assert_eq!(s, "'O''Brien \\ x'");
        s.clear();
        sql_lit(&Val::Bool(true), Dialect::Sqlite, &mut s);
        sql_lit(&Val::Bool(false), Dialect::Postgres, &mut s);
        sql_lit(&Val::Null, Dialect::MySql, &mut s);
        assert_eq!(s, "1FALSENULL");
        s.clear();
        sql_lit(&Val::Str("Hà \\ O'B".into()), Dialect::SqlServer, &mut s);
        sql_lit(&Val::Str("x".into()), Dialect::SqlServer, &mut s);
        sql_lit(&Val::Bool(true), Dialect::SqlServer, &mut s);
        assert_eq!(s, "N'Hà \\ O''B''x'1");
        assert_eq!(sql_ident("dbo.a]b", Dialect::SqlServer), "[dbo].[a]]b]");
        assert_eq!(sql_ident("a`b", Dialect::MySql), "`a``b`");
        assert_eq!(sql_ident("public.users", Dialect::Postgres), "\"public\".\"users\"");

        let cols = preset(0).1;
        let o = OutOpts { format: Format::Sql, table: "users".into(), dialect: Dialect::Postgres, create_table: true, ..OutOpts::default() };
        let g = run(&cols, 250, 4, &o);
        assert!(g.text.starts_with("CREATE TABLE IF NOT EXISTS \"users\" (\n  \"id\" BIGINT PRIMARY KEY,"));
        assert_eq!(g.text.matches("INSERT INTO \"users\"").count(), 3);
        assert_eq!(g.text.matches(");\n").count(), 4);
        assert!(g.text.trim_end().ends_with(");"));
        assert!(g.text.contains("TRUE") || g.text.contains("FALSE"));
        let g = run(&cols, 3, 4, &OutOpts { dialect: Dialect::SqlServer, table: "dbo.users".into(), ..o });
        assert!(g.text.starts_with("IF OBJECT_ID(N'[dbo].[users]', N'U') IS NULL\nCREATE TABLE [dbo].[users] (\n  [id] BIGINT PRIMARY KEY,"), "{}", g.text);
        assert!(g.text.contains(" NVARCHAR(255)") && !g.text.contains(" BOOLEAN") && !g.text.contains("TRUE") && !g.text.contains("FALSE"));
    }

    #[test]
    fn markdown_table() {
        let cols = vec![Column::new("name", Kind::Enum).with(|c| c.list = "a|b".into()), Column::new("n", Kind::Int)];
        let g = run(&cols, 3, 1, &opts(Format::Markdown));
        let lines: Vec<&str> = g.text.lines().collect();
        assert_eq!(lines[0], "| name | n |");
        assert_eq!(lines[1], "| --- | ---: |");
        assert_eq!(lines.len(), 5);
        assert!(lines[2].starts_with("| a\\|b |"));
    }

    #[test]
    fn emails_follow_the_name_and_stay_on_example_domains() {
        let cols = vec![Column::new("name", Kind::NameVi), Column::new("email", Kind::Email).with(|c| c.option = 2)];
        let spec = spec_of(&cols);
        for r in 0..300 {
            let v = row_values(&spec, 11, r);
            let (Val::Str(name), Val::Str(email)) = (&v[0], &v[1]) else { panic!() };
            let (local, dom) = email.split_once('@').unwrap();
            assert!(dom == "example.com" || dom == "example.org", "{email}");
            assert!(local.is_ascii() && !local.is_empty());
            let given = ascii_fold(name.rsplit(' ').next().unwrap());
            assert!(local.contains(&given), "{name} / {email}");
        }
        // English names when the first name column is English.
        let cols = vec![Column::new("n", Kind::NameEn), Column::new("e", Kind::Email).with(|c| c.unique = true)];
        let spec = spec_of(&cols);
        let mut seen = std::collections::HashSet::new();
        for r in 0..500 {
            let v = row_values(&spec, 3, r);
            let (Val::Str(name), Val::Str(email)) = (&v[0], &v[1]) else { panic!() };
            assert!(email.ends_with("@example.com"));
            assert!(email.contains(&ascii_fold(name.split(' ').nth(1).unwrap())) || email.starts_with(&ascii_fold(&name[..1])));
            assert!(seen.insert(email.clone()), "duplicate {email}");
            assert!(email.split('@').next().unwrap().ends_with(&(r + 1).to_string()));
        }
    }

    #[test]
    fn ascii_fold_vietnamese() {
        assert_eq!(ascii_fold("Đặng Thị Ngọc Ánh"), "dangthingocanh");
        assert_eq!(ascii_fold("Nguyễn Hữu Phúc"), "nguyenhuuphuc");
    }

    #[test]
    fn phones_are_vietnamese_mobiles() {
        let mut r = Rng::new(9);
        for _ in 0..200 {
            let a = phone(&mut r, 0);
            assert_eq!(a.len(), 10);
            assert!(VN_PREFIXES.contains(&&a[..3]));
            assert!(a.bytes().all(|b| b.is_ascii_digit()));
            let b = phone(&mut r, 1);
            assert_eq!(b.len(), 12);
            let c = phone(&mut r, 2);
            assert!(c.starts_with("+84 ") && !c.starts_with("+84 0"));
            assert_eq!(c.replace(' ', "").len(), 12);
        }
    }

    #[test]
    fn addresses_are_coherent() {
        let mut r = Rng::new(4);
        for _ in 0..200 {
            let a = address(&mut r, 0);
            let parts: Vec<&str> = a.split(", ").collect();
            assert_eq!(parts.len(), 4, "{a}");
            let (_, dists) = VN_PLACES.iter().find(|(p, _)| *p == parts[3]).unwrap();
            let (_, wards) = dists.iter().find(|(d, _)| *d == parts[2]).unwrap();
            assert!(wards.contains(&parts[1]));
        }
        let p = address(&mut r, 4);
        assert!(VN_PLACES.iter().any(|(x, _)| *x == p));
    }

    #[test]
    fn uuid_ip_url_color() {
        let mut r = Rng::new(2);
        for _ in 0..100 {
            let u = uuid_v4(&mut r);
            assert_eq!(u.len(), 36);
            assert_eq!(&u[14..15], "4");
            assert!(matches!(&u[19..20], "8" | "9" | "a" | "b"));
            let ip4 = ip(&mut r, 0);
            let o: Vec<u8> = ip4.split('.').map(|x| x.parse().unwrap()).collect();
            assert_eq!(o.len(), 4);
            assert!(o[0] != 10 && o[0] != 127 && o[0] < 224 && o[0] > 0);
            let pv = ip(&mut r, 1);
            assert!(pv.starts_with("10.") || pv.starts_with("172.") || pv.starts_with("192.168."));
            let v6 = ip(&mut r, 2);
            assert!(v6.starts_with("2001:db8:") && v6.split(':').count() == 8);
            let u = url(&mut r);
            assert!(u.starts_with("https://"));
            let host = u[8..].split('/').next().unwrap();
            assert!(host.contains("example."), "{u}");
        }
        let Val::Str(c) = gen_value(&Gen::Color(true), &mut r, 0, &person(&mut Rng::new(1)), false) else { panic!() };
        assert!(c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit() && !x.is_ascii_lowercase()));
    }

    #[test]
    fn numbers_dates_and_ranges() {
        assert_eq!(fmt_scaled(1250, 2), "12.50");
        assert_eq!(fmt_scaled(-5, 2), "-0.05");
        assert_eq!(fmt_scaled(7, 0), "7");
        assert_eq!(parse_scaled("12,5", 2), Some(1250));
        assert_eq!(parse_scaled("x", 2), None);
        let mut r = Rng::new(3);
        let who = person(&mut Rng::new(1));
        let g = compile_kind(&Column::new("d", Kind::Decimal).with(|c| {
            c.min = "1.5".into();
            c.max = "2".into();
            c.decimals = 1;
        }))
        .unwrap();
        assert_eq!(g, Gen::Decimal(15, 20, 1));
        for _ in 0..100 {
            let Val::Num(n, 1) = gen_value(&g, &mut r, 0, &who, false) else { panic!() };
            assert!((15..=20).contains(&n));
        }
        let g = compile_kind(&Column::new("d", Kind::Date).with(|c| {
            c.min = "2024-02-28".into();
            c.max = "2024-03-01".into();
        }))
        .unwrap();
        for _ in 0..50 {
            let Val::Str(s) = gen_value(&g, &mut r, 0, &who, false) else { panic!() };
            assert!(["2024-02-28", "2024-02-29", "2024-03-01"].contains(&s.as_str()), "{s}");
        }
        let g = compile_kind(&Column::new("t", Kind::DateTime).with(|c| {
            c.min = "2024-01-01".into();
            c.max = "2024-01-01".into();
            c.option = 1;
        }))
        .unwrap();
        let Val::Str(s) = gen_value(&g, &mut r, 0, &who, false) else { panic!() };
        assert!(s.starts_with("2024-01-01T"), "{s}");
        assert_eq!(gen_value(&Gen::Seq(10, 5), &mut r, 3, &who, false), Val::Int(25));
        assert_eq!(gen_value(&Gen::Seq(i64::MAX, 1), &mut r, 3, &who, false), Val::Int(i64::MAX));
        assert_eq!(gen_value(&Gen::Bool(100), &mut r, 0, &who, false), Val::Bool(true));
        assert_eq!(gen_value(&Gen::Bool(0), &mut r, 0, &who, false), Val::Bool(false));
    }

    #[test]
    fn datetimes_as_unix_timestamps() {
        // 2024-01-01T00:00:00Z is 1704067200; a date alone as "to" runs to 23:59:59.
        let col = |style: u8| {
            Column::new("t", Kind::DateTime).with(|c| {
                c.min = "2024-01-01".into();
                c.max = "2024-01-01".into();
                c.option = style;
            })
        };
        let who = person(&mut Rng::new(1));
        let secs = compile_kind(&col(2)).unwrap();
        let ms = compile_kind(&col(3)).unwrap();
        assert_eq!(secs, Gen::DateTime(1_704_067_200, 1_704_153_599, 2));
        assert_eq!(compile_kind(&col(9)).unwrap(), Gen::DateTime(1_704_067_200, 1_704_153_599, 3));
        for r in 0..50 {
            let Val::Int(s) = gen_value(&secs, &mut Rng::new(r), 0, &who, false) else { panic!() };
            let Val::Int(m) = gen_value(&ms, &mut Rng::new(r), 0, &who, false) else { panic!() };
            assert!((1_704_067_200..=1_704_153_599).contains(&s), "{s}");
            // The same stream gives the same instant, with milliseconds added.
            assert_eq!(m / 1000, s);
        }
        assert!(secs.numeric() && ms.numeric() && !compile_kind(&col(1)).unwrap().numeric());
        // Numbers in JSON, BIGINT in SQL, right-aligned in Markdown.
        let cols = vec![Column::new("id", Kind::Seq), col(2)];
        let v: serde_json::Value = serde_json::from_str(&run(&cols, 3, 1, &opts(Format::Json)).text).unwrap();
        assert!(v[0]["t"].is_i64());
        let o = OutOpts { format: Format::Sql, dialect: Dialect::Postgres, create_table: true, ..OutOpts::default() };
        assert!(run(&cols, 1, 1, &o).text.contains("\"t\" BIGINT NOT NULL"));
        assert_eq!(run(&cols, 1, 1, &opts(Format::Markdown)).text.lines().nth(1), Some("| ---: | ---: |"));
    }

    #[test]
    fn enum_lists() {
        assert_eq!(enum_items(" a, b ,,\nc "), vec!["a", "b", "c"]);
        let g = compile_kind(&Column::new("e", Kind::Enum).with(|c| c.list = "1, 2, 3".into())).unwrap();
        assert!(matches!(g, Gen::Enum(_, true)));
        let v = gen_value(&g, &mut Rng::new(1), 0, &person(&mut Rng::new(1)), false);
        assert!(matches!(v, Val::Int(1..=3)));
        // Leading zeros or signs stay text.
        let g = compile_kind(&Column::new("e", Kind::Enum).with(|c| c.list = "007, 2".into())).unwrap();
        assert!(matches!(g, Gen::Enum(_, false)));
        let g = compile_kind(&Column::new("e", Kind::Enum).with(|c| c.list = "+5, -2".into())).unwrap();
        assert!(matches!(g, Gen::Enum(_, false)));
        let g = compile_kind(&Column::new("e", Kind::Enum).with(|c| c.list = "-2, 0".into())).unwrap();
        assert!(matches!(g, Gen::Enum(_, true)));
    }

    #[test]
    fn patterns_fill_placeholders_and_keep_the_rest() {
        let mut r = Rng::new(3);
        for _ in 0..200 {
            let pat: Vec<char> = "ORD-##@^*\\#x".chars().collect();
            let s = pattern(&mut r, &pat);
            let b: Vec<char> = s.chars().collect();
            assert_eq!(b.len(), 11, "{s}");
            assert_eq!(&s[..4], "ORD-");
            assert!(b[4].is_ascii_digit() && b[5].is_ascii_digit());
            assert!(b[6].is_ascii_lowercase());
            assert!(b[7].is_ascii_uppercase());
            assert!(b[8].is_ascii_alphanumeric());
            assert_eq!(&s[9..], "#x");
        }
        // A trailing backslash is dropped, not a panic; non-ASCII is kept.
        assert_eq!(pattern(&mut r, &['\\']), "");
        assert_eq!(pattern(&mut r, &"Mã-".chars().collect::<Vec<_>>()), "Mã-");
        assert!(compile_kind(&Column::new("p", Kind::Pattern).with(|c| c.list = String::new())).is_err());
        assert!(compile_kind(&Column::new("p", Kind::Pattern).with(|c| c.list = "#".repeat(501))).is_err());
        let g = compile_kind(&Column::new("p", Kind::Pattern).with(|c| c.list = "##".into())).unwrap();
        assert!(matches!(gen_value(&g, &mut Rng::new(1), 0, &person(&mut Rng::new(1)), false), Val::Str(s) if s.len() == 2));
        // The kind's default pattern compiles.
        assert!(compile_kind(&Column::new("p", Kind::Pattern)).is_ok());
    }

    #[test]
    fn column_names_with_dots_are_one_identifier() {
        assert_eq!(sql_col("user.name", Dialect::Postgres), "\"user.name\"");
        assert_eq!(sql_col("a`b.c", Dialect::MySql), "`a``b.c`");
        assert_eq!(sql_col("q\"x", Dialect::Sqlite), "\"q\"\"x\"");
        let cols = vec![Column::new("id", Kind::Seq), Column::new("a.b", Kind::Int)];
        let o = OutOpts { format: Format::Sql, table: "s.t".into(), dialect: Dialect::Postgres, create_table: true, ..OutOpts::default() };
        let g = run(&cols, 2, 1, &o);
        assert!(g.text.contains("CREATE TABLE IF NOT EXISTS \"s\".\"t\""));
        assert!(g.text.contains("INSERT INTO \"s\".\"t\" (\"id\", \"a.b\")"), "{}", g.text);
    }

    #[test]
    fn validation_errors() {
        let cols = vec![
            Column::new("", Kind::Int),
            Column::new("a", Kind::Int).with(|c| c.min = "x".into()),
            Column::new("A", Kind::Int).with(|c| {
                c.min = "9".into();
                c.max = "1".into();
            }),
            Column::new("d", Kind::Date).with(|c| c.min = "2024-13-01".into()),
            Column::new("e", Kind::Enum).with(|c| c.list = " , ".into()),
        ];
        let errs = compile(&cols).unwrap_err();
        let idx: Vec<usize> = errs.iter().map(|e| e.0).collect();
        assert!(idx.contains(&0) && idx.contains(&1) && idx.contains(&3) && idx.contains(&4));
        // "A" repeats "a" and has from > to: two problems.
        assert_eq!(idx.iter().filter(|i| **i == 2).count(), 2);
        assert!(compile(&[]).is_err());
        for i in 0..PRESETS {
            assert!(compile(&preset(i).1).is_ok(), "preset {i}");
        }
    }

    #[test]
    fn nulls_follow_the_percentage() {
        let cols = vec![Column::new("x", Kind::Int).with(|c| c.nulls = 30)];
        let spec = spec_of(&cols);
        let n = (0..5000).filter(|r| row_values(&spec, 8, *r)[0] == Val::Null).count();
        assert!((1200..1800).contains(&n), "{n}");
    }

    #[test]
    fn cancel_and_progress() {
        let spec = spec_of(&preset(0).1);
        let cancel = AtomicBool::new(true);
        assert_eq!(generate(&spec, 10_000, 1, &opts(Format::Csv), MAX_OUT, &AtomicUsize::new(0), &cancel).unwrap_err(), Stop::Cancelled);
        let prog = AtomicUsize::new(0);
        let g = generate(&spec, 1234, 1, &opts(Format::Csv), MAX_OUT, &prog, &AtomicBool::new(false)).unwrap();
        assert_eq!(prog.load(Ordering::Relaxed), 1234);
        assert_eq!(g.rows, 1234);
        assert_eq!(g.preview.len(), PREVIEW_ROWS);
        assert_eq!(g.lines, 1235);
        assert_eq!(g.head.lines().count(), TEXT_LINES);
    }

    #[test]
    fn a_result_over_the_limit_stops() {
        let spec = spec_of(&preset(0).1);
        let go = |rows, max| generate(&spec, rows, 1, &opts(Format::Json), max, &AtomicUsize::new(0), &AtomicBool::new(false));
        let size = go(2000, MAX_OUT).unwrap().text.len();
        assert!(matches!(go(2000, size / 2), Err(Stop::TooBig(r)) if (512..=1024).contains(&r)));
        assert_eq!(go(2000, size * 2).unwrap().rows, 2000);
    }

    #[test]
    fn text_head_and_sizes() {
        assert_eq!(text_head("a\nb\nc\n", 2), ("a\nb".to_string(), 3));
        assert_eq!(text_head("a\nb", 5), ("a\nb".to_string(), 2));
        assert_eq!(human_size(500), "500 B");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(3 * 1024 * 1024), "3.0 MB");
    }

    #[test]
    fn saved_sets_and_names() {
        let mut sets = Vec::new();
        assert_eq!(upsert_set(&mut sets, " Users ", &preset(0).1), 0);
        assert_eq!(upsert_set(&mut sets, "users", &preset(1).1), 0);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].name, "Users");
        assert_eq!(sets[0].columns, preset(1).1);
        let cols = vec![Column::new("column", Kind::Int), Column::new("column_2", Kind::Int)];
        assert_eq!(free_name(&cols, "column"), "column_3");
        assert_eq!(free_name(&cols, "other"), "other");
    }

    #[test]
    fn settings_writes_keep_order_and_leave_no_temp_files() {
        let dir = std::env::temp_dir().join(format!("devsuite-tb-fake-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("native-tb-fake.json");
        // Newer save first, then an older one that arrives late: the older is dropped.
        let base = SAVE_SEQ.fetch_add(2, Ordering::SeqCst) + 1;
        assert_eq!(write_in_order(&path, "new", base + 1), Ok(true));
        assert_eq!(write_in_order(&path, "old", base), Ok(false));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        // Many writers at once: the file ends with the newest, whole.
        let first = SAVE_SEQ.fetch_add(16, Ordering::SeqCst) + 1;
        let hs: Vec<_> = (0..16u64)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || write_in_order(&path, &format!("save {}", first + i), first + i))
            })
            .collect();
        for h in hs {
            h.join().unwrap().unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("save {}", first + 15));
        // A write that fails (its folder is a file) is reported.
        let seq = SAVE_SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(write_in_order(&path.join("x.json"), "no", seq).is_err());
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 1, "temp files left: {:?}", left);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_counts_as_not_saved() {
        // `loaded` stays false: dropping this state writes nothing.
        let mut s = State::default();
        s.writing = 7;
        s.last_saved = Some(Saved::default());
        assert_eq!(s.save_done((6, Some("old".into()))), None);
        assert!(s.last_saved.is_some());
        assert_eq!(s.save_done((7, Some("disk full".into()))).as_deref(), Some("disk full"));
        assert!(s.last_saved.is_none() && s.failed.is_some() && s.writing == 0);
        s.writing = 8;
        s.last_saved = Some(Saved::default());
        assert_eq!(s.save_done((8, None)), None);
        assert!(s.last_saved.is_some() && s.writing == 0);
    }

    #[test]
    fn saved_file_round_trip_and_repair() {
        let mut s = Saved::default();
        s.sets.push(NamedSet { name: "A".into(), columns: preset(2).1, ..NamedSet::default() });
        s.current.out.format = Format::Sql;
        s.current.out.dialect = Dialect::Sqlite;
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(parse_saved(&text), Some(s));
        let fixed = parse_saved(r#"{"current":{"rows":0,"columns":[{"name":"x","kind":"uuid"}]},"sets":[{"name":" ","columns":[]}]}"#).unwrap();
        assert_eq!(fixed.current.rows, 1);
        assert_eq!(fixed.current.columns[0].kind, Kind::Uuid);
        assert!(fixed.sets.is_empty());
        assert!(parse_saved("not json").is_none());
    }

    #[test]
    fn big_runs_are_quick_enough() {
        let spec = spec_of(&preset(0).1);
        let g = generate(&spec, 20_000, 1, &opts(Format::Json), MAX_OUT, &AtomicUsize::new(0), &AtomicBool::new(false)).unwrap();
        assert_eq!(g.rows, 20_000);
        let v: serde_json::Value = serde_json::from_str(&g.text).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 20_000);
    }

    #[test]
    fn us_locale_phones_addresses_and_companies() {
        let mut r = Rng::new(3);
        for _ in 0..200 {
            let a = phone_us(&mut r, 0);
            assert!(a.len() == 14 && a.starts_with('(') && a[5..].starts_with(" 555-01"), "{a}");
            let b = phone_us(&mut r, 1);
            assert!(b.len() == 12 && b[3..].starts_with("-555-01"), "{b}");
            let c = phone_us(&mut r, 2);
            assert!(c.starts_with("+1 ") && c.contains(" 555 01"), "{c}");
            // Full addresses end with the state and a ZIP of that city.
            let full = address_us(&mut r, 0);
            let (rest, zip) = full.rsplit_once(' ').unwrap();
            assert!(zip.len() == 5 && zip.bytes().all(|b| b.is_ascii_digit()), "{full}");
            assert!(US_PLACES.iter().any(|(city, st, z3)| rest.ends_with(&format!("{city}, {st}")) && zip.starts_with(z3)), "{full}");
            let st = address_us(&mut r, 3);
            assert!(US_PLACES.iter().any(|(_, s, _)| st == *s));
            assert_eq!(address_us(&mut r, 4).len(), 5);
        }
        let cols = vec![Column::new("phone", Kind::PhoneVn), Column::new("addr", Kind::AddressVn), Column::new("co", Kind::Company), Column::new("n", Kind::Int)];
        let vi = compile_in(&cols, Locale::Vi).unwrap();
        let en = compile_in(&cols, Locale::En).unwrap();
        assert_eq!(vi.gens[0], Gen::Phone(0));
        assert_eq!(en.gens[..3], [Gen::PhoneUs(0), Gen::AddressUs(0), Gen::CompanyUs]);
        // The other columns do not change with the locale, and a run is reproducible.
        for row in 0..10 {
            assert_eq!(row_values(&vi, 9, row)[3], row_values(&en, 9, row)[3]);
            assert_eq!(row_values(&en, 9, row), row_values(&en, 9, row));
        }
        let Val::Str(co) = &row_values(&en, 1, 0)[2] else { panic!() };
        assert!(US_CO_KINDS.iter().any(|k| co.ends_with(k)), "{co}");
        assert_eq!(Kind::PhoneVn.label_in(Locale::Vi), Kind::PhoneVn.label());
        assert_ne!(Kind::PhoneVn.label_in(Locale::En), Kind::PhoneVn.label());
        assert_eq!(Kind::Int.label_in(Locale::En), Kind::Int.label());
        // Settings from before the locale read as Vietnamese.
        let old: Config = serde_json::from_str("{\"rows\": 5}").unwrap();
        assert_eq!(old.locale, Locale::Vi);
    }

    #[test]
    fn gender_matches_the_names_and_usernames_are_unique() {
        let cols = vec![
            Column::new("name", Kind::NameVi).with(|c| c.option = 1),
            Column::new("g", Kind::Gender),
            Column::new("g2", Kind::Gender).with(|c| c.option = 2),
            Column::new("u", Kind::Username).with(|c| c.unique = true),
            Column::new("u2", Kind::Username),
        ];
        let spec = spec_of(&cols);
        let mut seen = std::collections::HashSet::new();
        for r in 0..500 {
            let v = row_values(&spec, 21, r);
            let (Val::Str(given), Val::Str(g), Val::Str(g2), Val::Str(u), Val::Str(u2)) = (&v[0], &v[1], &v[2], &v[3], &v[4]) else { panic!("{v:?}") };
            let male = g == "Nam";
            assert!(male || g == "Nữ", "{g}");
            assert_eq!(g2, if male { "M" } else { "F" });
            let list = if male { VI_GIVEN_MALE } else { VI_GIVEN_FEMALE };
            assert!(list.contains(&given.as_str()), "{given} {g}");
            assert!(u.starts_with(&ascii_fold(given)) && u.ends_with(&(r + 1).to_string()), "{u}");
            assert!(u.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'_'), "{u}");
            assert!(seen.insert(u.clone()), "duplicate {u}");
            assert!(u2.starts_with(&ascii_fold(given)), "{u2}");
        }
        // English labels, and the old settings still read.
        let g = compile_kind(&Column::new("g", Kind::Gender).with(|c| c.option = 9)).unwrap();
        assert_eq!(g, Gen::Gender(2));
        let en = Gen::Gender(1);
        let who = person(&mut Rng::new(5));
        assert_eq!(gen_value(&en, &mut Rng::new(1), 0, &who, false), Val::Str(if who.male { "male" } else { "female" }.into()));
        let k: Kind = serde_json::from_str("\"username\"").unwrap();
        assert_eq!(k, Kind::Username);
        assert!(Kind::GROUPS.iter().any(|(_, ks)| ks.contains(&Kind::Gender) && ks.contains(&Kind::Username)));
    }

    #[test]
    fn preview_rows_copy_as_tsv() {
        assert_eq!(row_tsv(&[Some("a".into()), None, Some("b\tc\nd".into())]), "a\t\tb c d");
        assert_eq!(row_tsv(&[]), "");
    }

    #[test]
    fn sql_table_name_and_keys() {
        // A blank table name writes "data"; the field itself is left as typed.
        let o = OutOpts { format: Format::Sql, table: "  ".into(), create_table: true, ..OutOpts::default() };
        assert_eq!(o.table_name(), "data");
        let cols = vec![Column::new("id", Kind::Seq).with(|c| c.max = "0".into()), Column::new("e", Kind::Enum).with(|c| c.list = "x".repeat(300))];
        let g = run(&cols, 3, 1, &o);
        assert!(g.text.starts_with("CREATE TABLE IF NOT EXISTS `data`"), "{}", g.text);
        // A step-0 sequence repeats its number: not a primary key.
        assert!(!g.text.contains("PRIMARY KEY") && g.text.contains("`id` BIGINT NOT NULL"), "{}", g.text);
        assert!(g.text.contains("`e` TEXT NOT NULL"), "{}", g.text);
        assert!(g.text.contains("INSERT INTO `data`"));
        assert_eq!(OutOpts { table: " s.t ".into(), ..OutOpts::default() }.table_name(), "s.t");
    }

    #[test]
    fn templates_join_columns_of_the_row() {
        let tpl = |s: &str| Column::new("t", Kind::Template).with(|c| c.list = s.into());
        let cols = vec![
            Column::new("id", Kind::Seq),
            Column::new("first", Kind::NameVi).with(|c| c.option = 1),
            tpl("{first}-{ID}#{#} {{x}}"),
            Column::new("gone", Kind::Int).with(|c| c.nulls = 100),
            Column::new("t2", Kind::Template).with(|c| c.list = "[{t}|{gone}]".into()),
        ];
        let spec = spec_of(&cols);
        assert_eq!(spec.gens[2], Gen::Template(vec![TPart::Col(1), TPart::Lit("-".into()), TPart::Col(0), TPart::Lit("#".into()), TPart::Row, TPart::Lit(" {x}".into())]));
        for r in 0..20u64 {
            let v = row_values(&spec, 7, r);
            let Val::Str(given) = &v[1] else { panic!("{v:?}") };
            let want = format!("{given}-{n}#{n} {{x}}", n = r + 1);
            assert_eq!(v[2], Val::Str(want.clone()));
            // An earlier template can be used; a null value is empty.
            assert_eq!(v[4], Val::Str(format!("[{want}|]")));
        }
        // A template column does not change the others' values.
        let plain = spec_of(&cols[..2]);
        assert_eq!(row_values(&plain, 7, 3)[..], row_values(&spec, 7, 3)[..2]);
        // Its own nulls still apply.
        let mut c2 = cols.clone();
        c2[2].nulls = 100;
        assert_eq!(row_values(&spec_of(&c2), 7, 0)[2], Val::Null);
        // The default compiles: the row number.
        let g = compile(&[tpl("{#}")]).unwrap();
        assert_eq!(row_values(&g, 1, 4), vec![Val::Str("5".into())]);
        assert!(compile(&[Column::new("t", Kind::Template)]).is_ok());
        // Problems: unknown, itself, a later template, unclosed, empty name, empty text.
        let bad = |cols: &[Column], at: usize| compile(cols).unwrap_err().iter().any(|e| e.0 == at);
        assert!(bad(&[tpl("{nope}")], 0));
        assert!(bad(&[tpl("{t}")], 0));
        assert!(bad(&[tpl("{u}"), Column::new("u", Kind::Template)], 0));
        assert!(bad(&[tpl("{a")], 0));
        assert!(bad(&[tpl("x{ }")], 0));
        assert!(bad(&[tpl("  ")], 0));
        assert_eq!(parse_template("a}b{{").unwrap(), vec![TPart::Lit("a}b{".into())]);
        // Long text in SQL.
        let o = OutOpts { format: Format::Sql, dialect: Dialect::Postgres, create_table: true, ..OutOpts::default() };
        assert!(run(&[tpl("{#}")], 1, 1, &o).text.contains("\"t\" TEXT NOT NULL"));
    }

    #[test]
    fn nested_templates_do_not_explode() {
        // Ten columns, each 100 times the one before: 100^9 characters without the limit.
        let mut cols = vec![Column::new("c0", Kind::Template).with(|c| c.list = "{#}".into())];
        for i in 1..10 {
            cols.push(Column::new(&format!("c{i}"), Kind::Template).with(|c| c.list = format!("{{c{}}}", i - 1).repeat(100)));
        }
        let v = row_values(&spec_of(&cols), 1, 0);
        assert_eq!(v[1], Val::Str("1".repeat(100)));
        let Val::Str(last) = &v[9] else { panic!() };
        // Each level adds at most one whole part past the limit.
        assert!(last.len() >= TEMPLATE_MAX && last.len() <= 10 * TEMPLATE_MAX, "{}", last.len());
    }

    #[test]
    fn card_rows_never_exceed_their_room() {
        for room in [160.0f32, 230.0, 270.0, 310.0, 320.0, 420.0, 700.0] {
            let (name, kind, narrow) = card_widths(room);
            if narrow {
                assert_eq!(name, room);
            } else {
                assert!((name + 6.0 + kind - room).abs() < 0.01 && name >= 110.0, "{room}: {name} {kind}");
            }
        }
        assert!(card_widths(230.0).2 && !card_widths(320.0).2);
    }

    #[test]
    fn names_compare_without_case_in_vietnamese_too() {
        assert!(same_name("Tên", " TÊN "));
        assert!(!same_name("Tên", "Ten"));
        let errs = compile(&[Column::new("Đơn_giá", Kind::Int), Column::new("đơn_GIÁ", Kind::Int)]).unwrap_err();
        assert_eq!(errs.iter().map(|e| e.0).collect::<Vec<_>>(), vec![1]);
        assert_eq!(free_name(&[Column::new("CỘT", Kind::Int)], "cột"), "cột_2");
    }

    #[test]
    fn a_minute_as_to_runs_to_its_last_second() {
        assert_eq!(parse_datetime("2024-01-01 23:59", true), parse_datetime("2024-01-01", true));
        assert_eq!(parse_datetime("2024-01-01 23:59", false), Some(1_704_153_540));
        assert_eq!(parse_datetime("2024-01-01T23:59:10", true), Some(1_704_153_550));
    }

    #[test]
    fn column_set_files_round_trip_and_merge() {
        let sets = vec![NamedSet { name: "users".into(), columns: preset(0).1, table: Some("app.users".into()), locale: Some(Locale::En) }, NamedSet { name: "orders".into(), columns: preset(1).1, ..NamedSet::default() }];
        let text = templates_json(&sets);
        assert_eq!(parse_templates(&text).unwrap(), sets);
        // One set, a list of sets, a settings file.
        let one = serde_json::to_string(&sets[0]).unwrap();
        assert_eq!(parse_templates(&one).unwrap(), vec![sets[0].clone()]);
        let list = serde_json::to_string(&sets).unwrap();
        assert_eq!(parse_templates(&list).unwrap().len(), 2);
        let saved = Saved { sets: sets.clone(), ..Saved::default() };
        assert_eq!(parse_templates(&format!("\u{feff}{}", serde_json::to_string(&saved).unwrap())).unwrap(), sets);
        // Nameless or empty sets are left out; nothing usable is an error.
        assert_eq!(parse_templates("[{\"name\":\" x \",\"columns\":[{\"name\":\"a\",\"kind\":\"uuid\",\"nulls\":250}]},{\"name\":\"\",\"columns\":[{}]},{\"name\":\"e\"}]").unwrap().len(), 1);
        let x = &parse_templates("{\"name\":\" x \",\"columns\":[{\"name\":\"a\",\"kind\":\"uuid\",\"nulls\":250}]}").unwrap()[0];
        assert_eq!((x.name.as_str(), x.columns[0].nulls, x.columns[0].kind), ("x", 100, Kind::Uuid));
        assert!(parse_templates("[]").is_err());
        assert!(parse_templates("42").is_err());
        assert!(parse_templates("{oops").is_err());
        // Merging never replaces a set of the same name (any case): the new one gets a free name.
        let mut mine = vec![NamedSet { name: "USERS".into(), columns: vec![Column::new("id", Kind::Seq)], ..NamedSet::default() }, NamedSet { name: "keep".into(), columns: vec![Column::new("k", Kind::Int)], ..NamedSet::default() }];
        let before = mine.clone();
        assert_eq!(merge_sets(&mut mine, &sets), Merged { added: 2, renamed: vec!["users (2)".into()] });
        assert_eq!(mine[..2], before[..]);
        assert_eq!(mine[2], NamedSet { name: "users (2)".into(), ..sets[0].clone() });
        assert_eq!(mine[3], sets[1]);
        // The same file again adds nothing; a third version gets the next name.
        assert_eq!(merge_sets(&mut mine, &sets), Merged::default());
        assert_eq!(mine.len(), 4);
        let third = NamedSet { name: "Users".into(), columns: preset(2).1, ..NamedSet::default() };
        assert_eq!(merge_sets(&mut mine, &[third]).renamed, ["Users (3)"]);
    }

    #[test]
    fn multiples_stay_in_range_and_products_match() {
        assert_eq!(multiples(1, 10, 3), Some((1, 3)));
        assert_eq!(multiples(-7, -1, 3), Some((-2, -1)));
        assert_eq!(multiples(4, 5, 3), None);
        assert_eq!(multiples(i64::MIN, i64::MAX, 1), Some((i64::MIN, i64::MAX)));
        let price = Column::new("p", Kind::Decimal).with(|c| {
            c.min = "10500".into();
            c.max = "13000".into();
            c.step = "1000".into();
        });
        assert_eq!(compile_kind(&price).unwrap(), Gen::Multiple { lo: 11, hi: 13, step: 100_000, dec: Some(2) });
        let cols = [price.clone(), Column::new("n", Kind::Product), Column::new("c", Kind::Product).with(|c| c.option = 1)];
        let spec = spec_of(&cols);
        for r in 0..200 {
            let v = row_values(&spec, 5, r);
            assert!(["11000.00", "12000.00", "13000.00"].contains(&v[0].text().unwrap().as_str()), "{v:?}");
            assert!(PRODUCTS.iter().any(|x| v[1] == Val::Str(x.0.into()) && v[2] == Val::Str(x.1.into())), "{v:?}");
        }
        let o = OutOpts { format: Format::Sql, create_table: true, ..OutOpts::default() };
        assert!(run(&cols, 1, 1, &o).text.contains("`p` DECIMAL(20,2) NOT NULL"));
        // Zero, negative, not a number, or no multiple in the range.
        // Or finer than the column's two decimals.
        for bad in ["0", "-5", "x", "9000000", "0.015"] {
            assert!(compile_kind(&price.clone().with(|c| c.step = bad.into())).is_err(), "{bad}");
        }
        assert!(compile_kind(&price.clone().with(|c| c.step = "0.25".into())).is_ok());
        // A file from before the step reads as "any number".
        let old: Column = serde_json::from_str("{\"name\":\"a\",\"kind\":\"int\",\"min\":\"1\",\"max\":\"9\"}").unwrap();
        assert_eq!(compile_kind(&old).unwrap(), Gen::Int(1, 9));
    }

    #[test]
    fn vietnamese_sentences_are_whole() {
        let mut r = Rng::new(6);
        for n in 1..=5u8 {
            let s = sentences_vi(&mut r, n);
            assert_eq!(s.matches('.').count(), n as usize, "{s}");
            assert!(s.ends_with('.') && s.chars().next().unwrap().is_uppercase(), "{s}");
        }
    }

    #[test]
    fn quotes_and_backslashes_survive_every_format() {
        // One value with everything that needs escaping, as a cell and as a column name.
        let bad = "a\"b'c\\d|e;f";
        let cols = [Column::new(bad, Kind::Enum).with(|c| c.list = bad.into())];
        let v: serde_json::Value = serde_json::from_str(&run(&cols, 2, 1, &opts(Format::Json)).text).unwrap();
        assert_eq!(v[1][bad], bad);
        let nd = run(&cols, 2, 1, &opts(Format::Ndjson)).text;
        assert!(nd.lines().all(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()[bad] == bad));
        let csv = "\"a\"\"b'c\\d|e;f\"\r\n";
        assert_eq!(run(&cols, 1, 1, &opts(Format::Csv)).text, csv.repeat(2));
        let sql = |d| run(&cols, 1, 1, &OutOpts { dialect: d, table: "t".into(), ..opts(Format::Sql) }).text;
        assert_eq!(sql(Dialect::MySql), "INSERT INTO `t` (`a\"b'c\\d|e;f`) VALUES\n  ('a\"b''c\\\\d|e;f');\n");
        assert_eq!(sql(Dialect::Postgres), "INSERT INTO \"t\" (\"a\"\"b'c\\d|e;f\") VALUES\n  ('a\"b''c\\d|e;f');\n");
        assert_eq!(md_cell("a|b\\c\r\nd"), "a\\|b\\\\c d");
        // No empty identifiers from a stray dot.
        assert_eq!(sql_ident("users.", Dialect::Postgres), "\"users.\"");
        assert_eq!(sql_ident("app . users", Dialect::MySql), "`app`.`users`");
    }

    #[test]
    fn a_lone_empty_csv_cell_keeps_its_row() {
        let mut c = Column::new("x", Kind::Int);
        c.nulls = 100;
        assert_eq!(run(&[c], 2, 1, &opts(Format::Csv)).text, "x\r\n\"\"\r\n\"\"\r\n");
    }

    fn kinds(cols: &[Column]) -> Vec<(&str, Kind)> {
        cols.iter().map(|c| (c.name.as_str(), c.kind)).collect()
    }

    #[test]
    fn columns_from_create_table() {
        let sql = "-- customers, all\nCREATE TABLE IF NOT EXISTS `shop`.`customers` (\n  `id` BIGINT NOT NULL AUTO_INCREMENT, /* a, b */\n  full_name VARCHAR(120),\n  \"Email\" varchar(255) UNIQUE,\n  level ENUM('new','it''s, ok','gold') DEFAULT 'new' COMMENT 'x (y)',\n  price DECIMAL(5,2),\n  total DECIMAL(12,2),\n  is_vip tinyint(1),\n  ref_id CHAR(36),\n  created_at TIMESTAMP DEFAULT now(),\n  PRIMARY KEY (`id`, full_name),\n  KEY idx (level)\n) ENGINE=InnoDB;";
        let (table, cols) = columns_from_text(sql, Locale::Vi).unwrap();
        assert_eq!(table.as_deref(), Some("shop.customers"));
        assert_eq!(
            kinds(&cols),
            [("id", Kind::Seq), ("full_name", Kind::NameVi), ("Email", Kind::Email), ("level", Kind::Enum), ("price", Kind::Decimal), ("total", Kind::Decimal), ("is_vip", Kind::Bool), ("ref_id", Kind::Uuid), ("created_at", Kind::DateTime)]
        );
        assert_eq!(cols[3].list, "new, it’s  ok, gold");
        assert_eq!((cols[4].max.as_str(), cols[4].decimals), ("999", 2));
        assert_eq!((cols[5].max.as_str(), cols[5].decimals), ("2000000", 2));
        assert!(compile(&cols).is_ok());
        // Cut short, or nothing in it: no panic.
        assert_eq!(columns_from_text("create table t (a int, `tên", Locale::Vi).unwrap().1.len(), 2);
        assert!(columns_from_text("create table t (", Locale::Vi).is_err());
        assert!(columns_from_text("create table t ()", Locale::Vi).is_err());
    }

    #[test]
    fn columns_from_json_and_csv() {
        let (_, cols) = columns_from_text("[{\"id\": 1, \"firstName\": \"An\", \"score\": 1.5, \"day\": \"2024-05-01\", \"seen\": \"2024-05-01T10:00:00Z\", \"ok\": true, \"x\": null}]", Locale::En).unwrap();
        let mut got = kinds(&cols);
        got.sort_by_key(|k| k.0);
        assert_eq!(got, [("day", Kind::Date), ("firstName", Kind::NameEn), ("id", Kind::Seq), ("ok", Kind::Bool), ("score", Kind::Decimal), ("seen", Kind::DateTime), ("x", Kind::Lorem)]);
        assert_eq!(columns_from_text("{\"a\":1}\n{\"a\":2}", Locale::Vi).unwrap().1.len(), 1);
        // JSON that mentions a table is still JSON.
        assert_eq!(kinds(&columns_from_text("{\"create\": 1, \"note\": \"table (x)\"}", Locale::Vi).unwrap().1).len(), 2);
        assert!(columns_from_text("{oops", Locale::Vi).is_err());
        assert!(columns_from_text("  ", Locale::Vi).is_err());
        let (_, cols) = columns_from_text("id;\"Họ tên\";Số điện thoại;id\n1;An;09;2", Locale::Vi).unwrap();
        assert_eq!(kinds(&cols), [("id", Kind::Seq), ("Họ tên", Kind::NameVi), ("Số điện thoại", Kind::PhoneVn), ("id_2", Kind::Seq)]);
        assert_eq!(columns_from_text("email\r\nip_address\r\n", Locale::Vi).unwrap().1.iter().map(|c| c.kind).collect::<Vec<_>>(), [Kind::Email, Kind::Ip]);
    }

    #[test]
    fn guesses_follow_name_and_type() {
        let k = |n: &str, ty: &str| guess_column(n, ty, Locale::Vi).kind;
        assert_eq!(k("email_verified_at", ""), Kind::DateTime);
        assert_eq!(k("company_name", "text"), Kind::Company);
        assert_eq!(k("customerName", "text"), Kind::NameVi);
        assert_eq!(k("product_name", "text"), Kind::Lorem);
        assert_eq!(k("customer_id", "int"), Kind::Int);
        assert_eq!(k("total", "bigint"), Kind::Int);
        assert_eq!(name_words("createdAt"), ["created", "at"]);
        assert_eq!(name_words("  "), Vec::<String>::new());
        assert_eq!(guess_column("rate", "decimal(2,2)", Locale::Vi).max, "0");
    }
}
