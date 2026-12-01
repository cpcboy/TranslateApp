//! 纯结构化数值/日期/时间/比较符/币种/量纲/复合报价解析与精确校验（方案 A1 独立子模块）。
//! 仅作用于可完整结构化解析的数值单元格与短标签数值字段，不对自然语言交易正文做启发式语义推断。

use super::screen::{is_han_char, script_histogram, ScriptHistogram};

/// `[R6-P1-2 / R6-P2-NUM]` 结构化纯数值/日期/时间/币种表达式，用 ×10_000 精确整数刻度比较数值、正负号、币种与年月日，
/// 彻底解决短交易条款被删成裸数字（`满一百元减二十元 → ¥20`、`不可退还二十五美元五十美分 → $25.50`、`Do not refund twenty-five dollars and fifty cents. → $25.50`）
/// 以及纯数值被改错小数点/正负号/币种/日期（`9.99%`/`$25.05`/`23.5%`/`€25.50`/`11/18/2026`/`11/28/2062`/`235%`）的问题，同时支持中/日/韩/英/法/德/西/俄/阿纯数值直译。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrencyUnit {
    Usd,
    Eur,
    Gbp,
    Cny,
    Jpy,
    CnyOrJpy,
    Krw,
    Hkd,
    Aud,
    Cad,
    Sgd,
    Twd,
    Nzd,
    Chf,
    Rub,
    Inr,
    Brl,
    GenericDollar,
}

/// 单一权威 CJK 币种后缀表（按字长降序，多字币种优先于单字 `元`），由中文纯数解析器与阿拉伯数字+中文币种解析器共同复用，消除表间漂移。
const CJK_CURRENCY_SUFFIXES: &[(&str, CurrencyUnit)] = &[
    ("澳大利亚元", CurrencyUnit::Aud),
    ("澳大利亞元", CurrencyUnit::Aud),
    ("新加坡元", CurrencyUnit::Sgd),
    ("新加坡币", CurrencyUnit::Sgd),
    ("新加坡幣", CurrencyUnit::Sgd),
    ("新西兰元", CurrencyUnit::Nzd),
    ("新西蘭元", CurrencyUnit::Nzd),
    ("加拿大元", CurrencyUnit::Cad),
    ("瑞士法郎", CurrencyUnit::Chf),
    ("新台币", CurrencyUnit::Twd),
    ("新台幣", CurrencyUnit::Twd),
    ("人民币", CurrencyUnit::Cny),
    ("人民幣", CurrencyUnit::Cny),
    ("雷亚尔", CurrencyUnit::Brl),
    ("雷亞爾", CurrencyUnit::Brl),
    ("ポンド", CurrencyUnit::Gbp),
    ("ユーロ", CurrencyUnit::Eur),
    ("ドル", CurrencyUnit::Usd),
    ("美元", CurrencyUnit::Usd),
    ("美金", CurrencyUnit::Usd),
    ("欧元", CurrencyUnit::Eur),
    ("歐元", CurrencyUnit::Eur),
    ("英镑", CurrencyUnit::Gbp),
    ("英鎊", CurrencyUnit::Gbp),
    ("日元", CurrencyUnit::Jpy),
    ("日圓", CurrencyUnit::Jpy),
    ("韩元", CurrencyUnit::Krw),
    ("韓元", CurrencyUnit::Krw),
    ("港币", CurrencyUnit::Hkd),
    ("港幣", CurrencyUnit::Hkd),
    ("港元", CurrencyUnit::Hkd),
    ("澳元", CurrencyUnit::Aud),
    ("澳币", CurrencyUnit::Aud),
    ("澳幣", CurrencyUnit::Aud),
    ("加元", CurrencyUnit::Cad),
    ("加币", CurrencyUnit::Cad),
    ("加幣", CurrencyUnit::Cad),
    ("新币", CurrencyUnit::Sgd),
    ("新幣", CurrencyUnit::Sgd),
    ("台币", CurrencyUnit::Twd),
    ("台幣", CurrencyUnit::Twd),
    ("纽币", CurrencyUnit::Nzd),
    ("紐幣", CurrencyUnit::Nzd),
    ("纽元", CurrencyUnit::Nzd),
    ("紐元", CurrencyUnit::Nzd),
    ("瑞郎", CurrencyUnit::Chf),
    ("卢布", CurrencyUnit::Rub),
    ("盧布", CurrencyUnit::Rub),
    ("卢比", CurrencyUnit::Inr),
    ("盧比", CurrencyUnit::Inr),
    ("円", CurrencyUnit::Jpy),
    ("원", CurrencyUnit::Krw),
    ("元", CurrencyUnit::CnyOrJpy),
    ("圆", CurrencyUnit::CnyOrJpy),
    ("圓", CurrencyUnit::CnyOrJpy),
    ("块", CurrencyUnit::Cny),
    ("塊", CurrencyUnit::Cny),
];

impl CurrencyUnit {
    /// 有向币种兼容校验（`self` 为源端币种，`target` 为译文币种）：
    /// 允许源端模糊 `$` 细化为目标端具体美元/澳元/加元/港币/新币/新台币/纽币，也允许源端明确美元 `Usd` 写成 `$`，
    /// 但严禁源端明确的非美元前缀（`A$`/`C$`/`HK$`/`S$`/`NT$`/`NZ$`/澳元/加元/港币/新币/新台币/纽币）静默退化为裸 `$` 或 `美元`。
    fn matches(self, target: Self) -> bool {
        if self == target {
            return true;
        }
        use CurrencyUnit::*;
        match (self, target) {
            (GenericDollar, Usd | Aud | Cad | Hkd | Sgd | Twd | Nzd) | (Usd, GenericDollar) => true,
            (CnyOrJpy, Cny | Jpy) | (Cny | Jpy, CnyOrJpy) => true,
            _ => false,
        }
    }

    fn symmetric_compatible(self, other: Self) -> bool {
        self.matches(other) || other.matches(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SiUnit {
    Gram,
    Kilogram,
    Milligram,
    Meter,
    Centimeter,
    Millimeter,
    Kilometer,
    Liter,
    Milliliter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DurationUnit {
    Week,
    Day,
    Hour,
    Minute,
    Second,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumericComparator {
    Exact,
    Lt,
    Le,
    Gt,
    Ge,
    /// 自然语言柔性上界（如中文 `以下`/`以内`、英文 `under`/`below`/`within`），与同向自然语言或单侧上界兼容，但严禁把数学符号 `≤` 改坏为 `<`。
    SoftLe,
    /// 自然语言柔性下界（如中文 `以上`、英文 `over`/`above`），与同向自然语言或单侧下界兼容，但严禁把数学符号 `≥` 改坏为 `>`。
    SoftGe,
    PlusMinus,
}

impl NumericComparator {
    fn matches(self, other: Self) -> bool {
        if self == other {
            return true;
        }
        use NumericComparator::*;
        matches!(
            (self, other),
            (SoftLe, Le | Lt) | (Le | Lt, SoftLe) | (SoftGe, Ge | Gt) | (Ge | Gt, SoftGe)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuantityKind {
    Plain,
    Percent,
    Currency(CurrencyUnit),
    Si(SiUnit),
    Duration(DurationUnit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitDimension {
    Mass,
    Length,
    Volume,
    Duration,
}

const NUM_SCALE: i128 = 1_000_000_000;

impl QuantityKind {
    fn dimensional_factor(self) -> Option<(UnitDimension, i128)> {
        match self {
            QuantityKind::Si(SiUnit::Milligram) => Some((UnitDimension::Mass, 1)),
            QuantityKind::Si(SiUnit::Gram) => Some((UnitDimension::Mass, 1_000)),
            QuantityKind::Si(SiUnit::Kilogram) => Some((UnitDimension::Mass, 1_000_000)),
            QuantityKind::Si(SiUnit::Millimeter) => Some((UnitDimension::Length, 1)),
            QuantityKind::Si(SiUnit::Centimeter) => Some((UnitDimension::Length, 10)),
            QuantityKind::Si(SiUnit::Meter) => Some((UnitDimension::Length, 1_000)),
            QuantityKind::Si(SiUnit::Kilometer) => Some((UnitDimension::Length, 1_000_000)),
            QuantityKind::Si(SiUnit::Milliliter) => Some((UnitDimension::Volume, 1)),
            QuantityKind::Si(SiUnit::Liter) => Some((UnitDimension::Volume, 1_000)),
            QuantityKind::Duration(DurationUnit::Second) => Some((UnitDimension::Duration, 1)),
            QuantityKind::Duration(DurationUnit::Minute) => Some((UnitDimension::Duration, 60)),
            QuantityKind::Duration(DurationUnit::Hour) => Some((UnitDimension::Duration, 3_600)),
            QuantityKind::Duration(DurationUnit::Day) => Some((UnitDimension::Duration, 86_400)),
            QuantityKind::Duration(DurationUnit::Week) => Some((UnitDimension::Duration, 604_800)),
            _ => None,
        }
    }

    fn matches(self, other: Self) -> bool {
        match (self, other) {
            (QuantityKind::Plain, QuantityKind::Plain) => true,
            (QuantityKind::Percent, QuantityKind::Percent) => true,
            (QuantityKind::Currency(a), QuantityKind::Currency(b)) => a.matches(b),
            _ => match (self.dimensional_factor(), other.dimensional_factor()) {
                (Some((d1, _)), Some((d2, _))) => d1 == d2,
                _ => false,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarNumericExpr {
    Quantity {
        comp: NumericComparator,
        negative: bool,
        value_e9: i128,
        kind: QuantityKind,
    },
    Date {
        year: Option<u32>,
        month: u32,
        day: u32,
        ambiguous_md: bool,
    },
    YearMonth {
        year: u32,
        month: u32,
    },
    YearOnly(u32),
    Time {
        hour: u8,
        minute: u8,
        second: Option<u8>,
        pm: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedNumericExprInner {
    Single(ScalarNumericExpr),
    Range(ScalarNumericExpr, ScalarNumericExpr),
    Compound(Vec<ScalarNumericExpr>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ParsedNumericExpr(ParsedNumericExprInner);

impl ScalarNumericExpr {
    fn quantity_matches(
        c1: NumericComparator,
        n1: bool,
        v1: i128,
        k1: QuantityKind,
        c2: NumericComparator,
        n2: bool,
        v2: i128,
        k2: QuantityKind,
    ) -> bool {
        if !c1.matches(c2) {
            return false;
        }
        // `±0.5%` 为双向对称容差，不区分内部负号标记
        if c1 != NumericComparator::PlusMinus && n1 != n2 {
            return false;
        }
        if !k1.matches(k2) {
            return false;
        }
        match (k1.dimensional_factor(), k2.dimensional_factor()) {
            (Some((d1, f1)), Some((d2, f2))) if d1 == d2 => {
                match (v1.checked_mul(f1), v2.checked_mul(f2)) {
                    (Some(a), Some(b)) => a == b,
                    _ => false,
                }
            }
            _ => v1 == v2,
        }
    }

    fn matches(&self, other: &Self) -> bool {
        match (*self, *other) {
            (
                ScalarNumericExpr::Quantity { comp: c1, negative: n1, value_e9: v1, kind: k1 },
                ScalarNumericExpr::Quantity { comp: c2, negative: n2, value_e9: v2, kind: k2 },
            ) => Self::quantity_matches(c1, n1, v1, k1, c2, n2, v2, k2),
            (
                ScalarNumericExpr::Date { year: y1, month: m1, day: d1, ambiguous_md: a1 },
                ScalarNumericExpr::Date { year: y2, month: m2, day: d2, ambiguous_md: a2 },
            ) => {
                let year_ok = match (y1, y2) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) => true,
                    _ => false,
                };
                if !year_ok {
                    return false;
                }
                if m1 == m2 && d1 == d2 {
                    return true;
                }
                (a1 || a2) && m1 == d2 && d1 == m2
            }
            (
                ScalarNumericExpr::YearMonth { year: y1, month: m1 },
                ScalarNumericExpr::YearMonth { year: y2, month: m2 },
            ) => y1 == y2 && m1 == m2,
            (ScalarNumericExpr::YearOnly(y1), ScalarNumericExpr::YearOnly(y2)) => y1 == y2,
            (
                ScalarNumericExpr::YearOnly(y),
                ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative: false, value_e9, kind: QuantityKind::Plain },
            )
            | (
                ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative: false, value_e9, kind: QuantityKind::Plain },
                ScalarNumericExpr::YearOnly(y),
            ) => value_e9 == (y as i128) * NUM_SCALE,
            (
                ScalarNumericExpr::Time { hour: h1, minute: m1, second: s1, pm: p1 },
                ScalarNumericExpr::Time { hour: h2, minute: m2, second: s2, pm: p2 },
            ) => {
                if m1 != m2 {
                    return false;
                }
                let sec_ok = match (s1, s2) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) | (Some(0), None) | (None, Some(0)) => true,
                    _ => false,
                };
                if !sec_ok {
                    return false;
                }
                let to_24 = |h: u8, pm: Option<bool>| -> Option<u8> {
                    match pm {
                        Some(true) => Some(if h == 12 { 12 } else if h < 12 { h + 12 } else { h }),
                        Some(false) => Some(if h == 12 { 0 } else { h }),
                        None => None,
                    }
                };
                // 严格按 24 小时制比对（`上午十一点四十五分` 11 == 11 匹配 `11:45`；`下午三点十五分` 15 != 3 拦截 `03:15`；`12:00` 12 != 0 拦截 `12:00 AM`）
                match (to_24(h1, p1), to_24(h2, p2)) {
                    (Some(a), Some(b)) => a == b,
                    (Some(a), None) => a == h2,
                    (None, Some(b)) => h1 == b,
                    (None, None) => h1 == h2,
                }
            }
            _ => false,
        }
    }
}

impl ParsedNumericExpr {
    pub(super) fn matches(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (ParsedNumericExprInner::Single(a), ParsedNumericExprInner::Single(b)) => a.matches(b),
            (ParsedNumericExprInner::Range(a1, b1), ParsedNumericExprInner::Range(a2, b2)) => {
                a1.matches(a2) && b1.matches(b2)
            }
            (ParsedNumericExprInner::Compound(a), ParsedNumericExprInner::Compound(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.matches(y))
            }
            _ => false,
        }
    }
}

fn parse_ascii_decimal_e9(s: &str) -> Option<i128> {
    // 兼容所有 Unicode 空白千分位（如法语 NBSP `\u{00A0}`、NNBSP `\u{202F}`）
    let compact: String = s.chars().filter(|&c| !c.is_whitespace() && c != '_').collect();
    if compact.is_empty() {
        return None;
    }
    // 兼容欧陆逗号小数（`23,5` / `25,50` / `0,125` / `0,00315` / `1.234,56`）、欧陆多点千分位（`1.000.000`）与美式千分位逗号（`1,234.56` / `1,234,567`）
    let comma_count = compact.chars().filter(|&c| c == ',').count();
    let dot_count = compact.chars().filter(|&c| c == '.').count();
    let clean = if comma_count == 1 && dot_count == 0 {
        let pos = compact.find(',')?;
        let before = &compact[..pos];
        let after = &compact[pos + 1..];
        if before.is_empty() || after.is_empty() || !before.chars().all(|c| c.is_ascii_digit()) || !after.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if (1..=2).contains(&after.len()) || (4..=9).contains(&after.len()) || (after.len() == 3 && before == "0") {
            format!("{before}.{after}")
        } else if after.len() == 3 && (1..=3).contains(&before.len()) {
            format!("{before}{after}")
        } else {
            return None;
        }
    } else if comma_count == 0 && dot_count >= 2 {
        let segs: Vec<&str> = compact.split('.').collect();
        if segs.len() >= 3
            && (1..=3).contains(&segs[0].len())
            && segs[0].chars().all(|c| c.is_ascii_digit())
            && segs[1..].iter().all(|p| p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
        {
            compact.replace('.', "")
        } else {
            return None;
        }
    } else if comma_count == 1 && dot_count >= 1 && compact.rfind(',') > compact.rfind('.') {
        let pos = compact.rfind(',')?;
        let int_s = &compact[..pos];
        let frac_s = &compact[pos + 1..];
        let segs: Vec<&str> = int_s.split('.').collect();
        if segs.len() >= 2
            && (1..=3).contains(&segs[0].len())
            && segs[0].chars().all(|c| c.is_ascii_digit())
            && segs[1..].iter().all(|p| p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
            && !frac_s.is_empty()
            && frac_s.chars().all(|c| c.is_ascii_digit())
        {
            format!("{}.{frac_s}", int_s.replace('.', ""))
        } else {
            return None;
        }
    } else if comma_count >= 1 {
        let (int_s, frac_opt) = match compact.split_once('.') {
            Some((l, r)) => (l, Some(r)),
            None => (compact.as_str(), None),
        };
        let segs: Vec<&str> = int_s.split(',').collect();
        if segs.len() >= 2
            && (1..=3).contains(&segs[0].len())
            && segs[0].chars().all(|c| c.is_ascii_digit())
            && segs[1..].iter().all(|p| p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
        {
            match frac_opt {
                Some(f) => format!("{}.{f}", int_s.replace(',', "")),
                None => int_s.replace(',', ""),
            }
        } else {
            return None;
        }
    } else {
        compact
    };
    let mut parts = clean.split('.');
    let int_part = parts.next()?;
    let frac_part = parts.next();
    if parts.next().is_some() {
        return None;
    }
    if int_part.is_empty() || !int_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let int_val: i128 = int_part.parse().ok()?;
    let mut frac_e9: i128 = 0;
    if let Some(fp) = frac_part {
        if fp.is_empty() || fp.len() > 9 || !fp.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let mut mult = NUM_SCALE / 10;
        for ch in fp.chars() {
            let d = (ch as u8 - b'0') as i128;
            frac_e9 += d * mult;
            mult /= 10;
        }
    }
    int_val.checked_mul(NUM_SCALE)?.checked_add(frac_e9)
}

fn cjk_digit_value(ch: char) -> Option<i128> {
    match ch {
        '0' | '零' | '〇' | '０' => Some(0),
        '1' | '一' | '壹' | '１' => Some(1),
        '2' | '二' | '两' | '兩' | '貳' | '贰' | '２' => Some(2),
        '3' | '三' | '參' | '参' | '叁' | '３' => Some(3),
        '4' | '四' | '肆' | '４' => Some(4),
        '5' | '五' | '伍' | '５' => Some(5),
        '6' | '六' | '陸' | '陆' | '６' => Some(6),
        '7' | '七' | '柒' | '７' => Some(7),
        '8' | '八' | '捌' | '８' => Some(8),
        '9' | '九' | '玖' | '９' => Some(9),
        _ => None,
    }
}

fn ascii_or_fullwidth_digit(ch: char) -> Option<i128> {
    match ch {
        '0'..='9' => Some((ch as u8 - b'0') as i128),
        '０'..='９' => Some((ch as u32 - '０' as u32) as i128),
        _ => None,
    }
}

/// 解析中文/日文汉字整数（支持逐位年份如 `二〇二六`、常规位值如 `一百二十三万四千五百六十七`、阿拉伯数字混写如 `2026` / `10万` / `25万` / `10万5000`）。
fn parse_cjk_integer(s: &str) -> Option<i128> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if s.chars().all(|c| ascii_or_fullwidth_digit(c).is_some() || c == ',') {
        let mut acc: i128 = 0;
        let mut saw = false;
        for ch in s.chars() {
            if let Some(d) = ascii_or_fullwidth_digit(ch) {
                acc = acc.checked_mul(10)?.checked_add(d)?;
                saw = true;
            }
        }
        return if saw { Some(acc) } else { None };
    }
    // 纯逐位数字（如 `二〇二六`、`二零二六`）
    if s.chars().all(|c| cjk_digit_value(c).is_some()) {
        let mut acc: i128 = 0;
        for ch in s.chars() {
            acc = acc.checked_mul(10)?.checked_add(cjk_digit_value(ch)?)?;
        }
        return Some(acc);
    }
    let chars: Vec<char> = s.chars().collect();
    let mut total: i128 = 0;
    let mut section: i128 = 0;
    let mut current: Option<i128> = None;
    let mut saw_any = false;
    let mut idx = 0usize;
    while idx < chars.len() {
        let ch = chars[idx];
        if ascii_or_fullwidth_digit(ch).is_some() {
            if current.is_some() {
                return None;
            }
            let mut run_val: i128 = 0;
            while idx < chars.len() {
                if let Some(d) = ascii_or_fullwidth_digit(chars[idx]) {
                    run_val = run_val.checked_mul(10)?.checked_add(d)?;
                    idx += 1;
                } else if chars[idx] == ',' {
                    idx += 1;
                } else {
                    break;
                }
            }
            current = Some(run_val);
            saw_any = true;
            continue;
        }
        if let Some(d) = cjk_digit_value(ch) {
            if d == 0 {
                if let Some(c) = current.take() {
                    section = section.checked_add(c)?;
                }
            } else {
                if current.is_some() {
                    return None;
                }
                current = Some(d);
            }
            saw_any = true;
            idx += 1;
        } else {
            let unit = match ch {
                '十' | '拾' => 10i128,
                '百' | '佰' => 100,
                '千' | '仟' => 1000,
                '万' | '萬' => {
                    let s_val = section.checked_add(current.take().unwrap_or(0))?;
                    let mult_val = if s_val == 0 && !saw_any { 1 } else { s_val };
                    total = total.checked_add(mult_val.checked_mul(10_000)?)?;
                    section = 0;
                    saw_any = true;
                    idx += 1;
                    continue;
                }
                '亿' | '億' => {
                    let s_val = section.checked_add(current.take().unwrap_or(0))?;
                    let mult_val = if s_val == 0 && !saw_any { 1 } else { s_val };
                    total = total.checked_add(mult_val.checked_mul(100_000_000)?)?;
                    section = 0;
                    saw_any = true;
                    idx += 1;
                    continue;
                }
                _ => return None,
            };
            let val = current.take().unwrap_or(1);
            section = section.checked_add(val.checked_mul(unit)?)?;
            saw_any = true;
            idx += 1;
        }
    }
    if !saw_any {
        return None;
    }
    total.checked_add(section)?.checked_add(current.unwrap_or(0))
}

fn parse_cjk_decimal_e9(s: &str) -> Option<i128> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(v) = parse_ascii_decimal_e9(s) {
        return Some(v);
    }
    // 支持 `<小数/阿拉伯数>(万|萬|亿|億)`（如 `2.5万`、`25万`、`10万`、`二点五万`、`1.2亿`）
    for (scale_ch, mult) in [('万', 10_000i128), ('萬', 10_000), ('亿', 100_000_000), ('億', 100_000_000)] {
        if let Some(head) = s.strip_suffix(scale_ch) {
            let head = head.trim();
            if !head.is_empty() && (parse_ascii_decimal_e9(head).is_some() || head.contains('点') || head.contains('點') || head.contains('.')) {
                if let Some(v) = parse_cjk_decimal_e9(head) {
                    return v.checked_mul(mult);
                }
            }
        }
    }
    let dot_pos = s.find('点').or_else(|| s.find('點')).or_else(|| s.find('.'));
    if let Some(pos) = dot_pos {
        let dot_len = s[pos..].chars().next()?.len_utf8();
        let int_str = &s[..pos];
        let frac_str = &s[pos + dot_len..];
        let int_val = parse_cjk_integer(int_str)?;
        if frac_str.is_empty() || frac_str.chars().count() > 9 {
            return None;
        }
        let mut frac_e9: i128 = 0;
        let mut mult = NUM_SCALE / 10;
        for ch in frac_str.chars() {
            let d = cjk_digit_value(ch)?;
            frac_e9 += d * mult;
            mult /= 10;
        }
        int_val.checked_mul(NUM_SCALE)?.checked_add(frac_e9)
    } else {
        parse_cjk_integer(s)?.checked_mul(NUM_SCALE)
    }
}

/// `[R7-P2-1]` 解析标准中文/票据大写人民币金额（如 `壹佰元整`、`壹佰贰拾叁元肆角伍分`、`二十五元五角`、`伍拾元零伍分`、`一百元正`）。
fn parse_cjk_rmb_parts_e9(s: &str) -> Option<i128> {
    let mut r = s.trim();
    if r.is_empty() {
        return None;
    }
    // 剥离尾随票据校验字 `整` / `正`（仅当紧跟在 `元`/`圆`/`圓`/`角`/`分` 之后）
    if let Some(before) = r.strip_suffix('整').or_else(|| r.strip_suffix('正')) {
        if before.ends_with(|c: char| matches!(c, '元' | '圆' | '圓' | '角' | '分')) {
            r = before;
        } else {
            return None;
        }
    }
    let mp = r.find(|c: char| matches!(c, '元' | '圆' | '圓' | '块' | '塊'))?;
    let sep_len = r[mp..].chars().next()?.len_utf8();
    let major_s = &r[..mp];
    let mut tail = r[mp + sep_len..].trim();
    let major_e9 = parse_cjk_decimal_e9(major_s)?;
    if tail.is_empty() {
        return Some(major_e9);
    }
    // 允许 `元` 与辅币之间的可选 `零` / `〇`（如 `伍拾元零伍分`）
    tail = tail.trim_start_matches(|c: char| matches!(c, '零' | '〇')).trim();
    if tail.is_empty() {
        return None;
    }
    let mut extra_e9: i128 = 0;
    let mut consumed = false;
    if let Some(jp) = tail.find('角').or_else(|| tail.find('毛')) {
        let j_len = tail[jp..].chars().next()?.len_utf8();
        let j_val = parse_cjk_integer(&tail[..jp])?;
        if !(0..10).contains(&j_val) {
            return None;
        }
        extra_e9 = extra_e9.checked_add(j_val.checked_mul(NUM_SCALE / 10)?)?;
        tail = tail[jp + j_len..].trim().trim_start_matches(|c: char| matches!(c, '零' | '〇')).trim();
        consumed = true;
    }
    if !tail.is_empty() {
        let fp = tail.find('分')?;
        let f_len = '分'.len_utf8();
        let rem_after_f = tail[fp + f_len..].trim();
        if !rem_after_f.is_empty() {
            return None;
        }
        let f_val = parse_cjk_integer(&tail[..fp])?;
        if !(0..10).contains(&f_val) {
            return None;
        }
        extra_e9 = extra_e9.checked_add(f_val.checked_mul(NUM_SCALE / 100)?)?;
        consumed = true;
    }
    if !consumed {
        return None;
    }
    major_e9.checked_add(extra_e9)
}

fn strip_symbolic_comparator(s: &str) -> (NumericComparator, &str) {
    let t = s.trim();
    for (p, c) in [
        ("<=", NumericComparator::Le),
        (">=", NumericComparator::Ge),
        ("+/-", NumericComparator::PlusMinus),
        ("+-", NumericComparator::PlusMinus),
        ("＋/－", NumericComparator::PlusMinus),
        ("≤", NumericComparator::Le),
        ("≦", NumericComparator::Le),
        ("≥", NumericComparator::Ge),
        ("≧", NumericComparator::Ge),
        ("±", NumericComparator::PlusMinus),
        ("<", NumericComparator::Lt),
        (">", NumericComparator::Gt),
    ] {
        if let Some(rest) = t.strip_prefix(p) {
            return (c, rest.trim());
        }
    }
    (NumericComparator::Exact, t)
}

fn parse_cjk_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    // 1) 纯年份：`2026年` / `二〇二六年`
    if let Some(yr_s) = trimmed.strip_suffix('年') {
        if !yr_s.contains('月') && !yr_s.contains('日') {
            if let Some(y) = parse_cjk_integer(yr_s) {
                if (1900..=2200).contains(&y) {
                    return Some(ScalarNumericExpr::YearOnly(y as u32));
                }
            }
        }
    }
    // 1b) 年月：`2026年11月` / `二〇二六年十一月`
    if trimmed.contains('年') && trimmed.ends_with('月') && !trimmed.contains('日') {
        if let Some(yp) = trimmed.find('年') {
            let y = parse_cjk_integer(&trimmed[..yp])?;
            let m_str = trimmed[yp + '年'.len_utf8()..].trim_end_matches('月');
            let m = parse_cjk_integer(m_str)?;
            if (1900..=2200).contains(&y) && (1..=12).contains(&m) {
                return Some(ScalarNumericExpr::YearMonth {
                    year: y as u32,
                    month: m as u32,
                });
            }
        }
    }
    // 2) 中日文日期：`二〇二六年十一月二十八日` / `2026年11月28日` / `十一月二十八日` / `11月28日`
    if trimmed.contains('月') && (trimmed.ends_with('日') || trimmed.ends_with('号') || trimmed.ends_with('號')) {
        let body = trimmed.trim_end_matches(|c: char| matches!(c, '日' | '号' | '號'));
        let (year_opt, rest) = if let Some(yp) = body.find('年') {
            let y = parse_cjk_integer(&body[..yp])?;
            if !(1900..=2200).contains(&y) {
                return None;
            }
            (Some(y as u32), &body[yp + '年'.len_utf8()..])
        } else {
            (None, body)
        };
        let mp = rest.find('月')?;
        let m = parse_cjk_integer(&rest[..mp])?;
        let d = parse_cjk_integer(&rest[mp + '月'.len_utf8()..])?;
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Some(ScalarNumericExpr::Date {
                year: year_opt,
                month: m as u32,
                day: d as u32,
                ambiguous_md: false,
            });
        }
    }
    // 3) 中日文时间：`上午十一点四十五分` / `下午三点十五分` / `下午三点` / `午後3時` / `午前十時三十分`
    if trimmed.contains('点') || trimmed.contains('點') || trimmed.contains('时') || trimmed.contains('時') {
        let mut work = trimmed;
        let mut pm: Option<bool> = None;
        for (pref, is_pm) in [
            ("上午", false),
            ("早上", false),
            ("清晨", false),
            ("凌晨", false),
            ("午前", false),
            ("下午", true),
            ("晚上", true),
            ("傍晚", true),
            ("午後", true),
        ] {
            if let Some(rest) = work.strip_prefix(pref) {
                pm = Some(is_pm);
                work = rest.trim();
                break;
            }
        }
        if let Some(hp) = work.find(|c: char| matches!(c, '点' | '點' | '时' | '時')) {
            let h_sep_len = work[hp..].chars().next()?.len_utf8();
            let h_str = &work[..hp];
            let after_h = &work[hp + h_sep_len..];
            if !trimmed.contains("百分之")
                && !trimmed.contains("パーセント")
                && !trimmed.ends_with("小时")
                && !trimmed.ends_with("小時")
                && !trimmed.ends_with("時間")
                && !trimmed.ends_with("分钟")
                && !trimmed.ends_with("分鐘")
                && !trimmed.ends_with("秒钟")
                && !trimmed.ends_with("秒鐘")
            {
                if let Some(h) = parse_cjk_integer(h_str) {
                    if (0..=23).contains(&h) {
                        let min_opt: Option<(u8, Option<u8>)> = if after_h.is_empty() || after_h == "整" || after_h == "钟" || after_h == "鐘" {
                            Some((0, None))
                        } else if after_h == "半" {
                            Some((30, None))
                        } else if let Some(fp) = after_h.find('分') {
                            parse_cjk_integer(&after_h[..fp]).and_then(|m_val| {
                                if !(0..=59).contains(&m_val) {
                                    return None;
                                }
                                let rem = &after_h[fp + '分'.len_utf8()..];
                                let s_opt = if rem.is_empty() {
                                    Some(None)
                                } else if let Some(sec_s) = rem.strip_suffix('秒') {
                                    parse_cjk_integer(sec_s).and_then(|sv| {
                                        if (0..=59).contains(&sv) { Some(Some(sv as u8)) } else { None }
                                    })
                                } else {
                                    None
                                }?;
                                Some((m_val as u8, s_opt))
                            })
                        } else {
                            None
                        };
                        if let Some((minute, second)) = min_opt {
                            return Some(ScalarNumericExpr::Time {
                                hour: h as u8,
                                minute,
                                second,
                                pm,
                            });
                        }
                    }
                }
            }
        }
    }

    // 4) 比较符 + 符号 + 百分比 / 货币 / 计量 / 时长 / 纯数
    let (comp, after_comp) = strip_symbolic_comparator(trimmed);
    let mut work = after_comp;
    let mut negative = false;
    if comp != NumericComparator::PlusMinus {
        for neg in ["负", "負", "マイナス", "-", "−"] {
            if let Some(r) = work.strip_prefix(neg) {
                negative = true;
                work = r.trim();
                break;
            }
        }
        if !negative {
            for pos in ["正", "プラス", "+"] {
                if let Some(r) = work.strip_prefix(pos) {
                    work = r.trim();
                    break;
                }
            }
        }
    }
    if let Some(pct_s) = work.strip_prefix("百分之") {
        let v = parse_cjk_decimal_e9(pct_s)?;
        return Some(ScalarNumericExpr::Quantity {
            comp,
            negative,
            value_e9: v,
            kind: QuantityKind::Percent,
        });
    }
    for pct_suf in ["パーセント", "%", "％"] {
        if let Some(pct_s) = work.strip_suffix(pct_suf) {
            let v = parse_cjk_decimal_e9(pct_s)?;
            return Some(ScalarNumericExpr::Quantity {
                comp,
                negative,
                value_e9: v,
                kind: QuantityKind::Percent,
            });
        }
    }
    // 4a) 中文前缀币种优先（如 `人民币一百元` / `人民币壹佰元整` / `人民币壹佰贰拾叁元肆角伍分` / `港币五十元` / `新台币一千元`）
    for (pref, unit) in [
        ("人民币", CurrencyUnit::Cny),
        ("人民幣", CurrencyUnit::Cny),
        ("新台币", CurrencyUnit::Twd),
        ("新台幣", CurrencyUnit::Twd),
        ("台币", CurrencyUnit::Twd),
        ("台幣", CurrencyUnit::Twd),
        ("港币", CurrencyUnit::Hkd),
        ("港幣", CurrencyUnit::Hkd),
        ("新加坡元", CurrencyUnit::Sgd),
        ("新币", CurrencyUnit::Sgd),
        ("新幣", CurrencyUnit::Sgd),
        ("新西兰元", CurrencyUnit::Nzd),
        ("新西蘭元", CurrencyUnit::Nzd),
        ("纽币", CurrencyUnit::Nzd),
        ("紐幣", CurrencyUnit::Nzd),
    ] {
        if let Some(rest) = work.strip_prefix(pref) {
            let r = rest.trim();
            if let Some(v) = parse_cjk_rmb_parts_e9(r) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Currency(unit),
                });
            }
            let num_s = r.trim_end_matches(|c: char| matches!(c, '元' | '圆' | '圓' | '块' | '塊' | '整' | '正'));
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Currency(unit),
                });
            }
        }
    }
    // 4b) 复式货币（含标准中文票据 `壹佰贰拾叁元肆角伍分` / `壹佰元整` 及美元/欧元/英镑辅币；不误抢非人民币多字币种）
    for (major, minor, unit, minor_scale) in [
        ("美元", "美分", CurrencyUnit::Usd, 100i128),
        ("美金", "美分", CurrencyUnit::Usd, 100),
        ("欧元", "欧分", CurrencyUnit::Eur, 100),
        ("歐元", "歐分", CurrencyUnit::Eur, 100),
        ("英镑", "便士", CurrencyUnit::Gbp, 100),
        ("英鎊", "便士", CurrencyUnit::Gbp, 100),
    ] {
        if let Some(mp) = work.find(major) {
            let tail = work[mp + major.len()..].trim();
            if !tail.is_empty() {
                if let Some(minor_s) = tail.strip_suffix(minor) {
                    if let (Some(major_e9), Some(minor_val)) = (
                        parse_cjk_decimal_e9(&work[..mp]),
                        parse_cjk_integer(minor_s),
                    ) {
                        if minor_val >= 0 && minor_val < minor_scale {
                            let add_e9 = minor_val.checked_mul(NUM_SCALE / minor_scale)?;
                            return Some(ScalarNumericExpr::Quantity {
                                comp,
                                negative,
                                value_e9: major_e9.checked_add(add_e9)?,
                                kind: QuantityKind::Currency(unit),
                            });
                        }
                    }
                }
            }
        }
    }
    let has_non_cny_named_currency = CJK_CURRENCY_SUFFIXES.iter().any(|&(suf, u)| {
        !matches!(u, CurrencyUnit::Cny | CurrencyUnit::CnyOrJpy) && work.contains(suf)
    });
    if (work.contains('角') || work.contains('分') || work.ends_with("元整") || work.ends_with("元正") || work.ends_with("圆整") || work.ends_with("圓整"))
        && !has_non_cny_named_currency
    {
        if let Some(v) = parse_cjk_rmb_parts_e9(work) {
            return Some(ScalarNumericExpr::Quantity {
                comp,
                negative,
                value_e9: v,
                kind: QuantityKind::Currency(CurrencyUnit::Cny),
            });
        }
    }
    // 4c) 独立辅币（如 `五十美分` → `$0.50`、`五十欧分` → `€0.50`）
    for (minor_suf, unit, scale) in [
        ("美分", CurrencyUnit::Usd, 100i128),
        ("欧分", CurrencyUnit::Eur, 100),
        ("歐分", CurrencyUnit::Eur, 100),
        ("便士", CurrencyUnit::Gbp, 100),
    ] {
        if let Some(num_s) = work.strip_suffix(minor_suf) {
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v / scale,
                    kind: QuantityKind::Currency(unit),
                });
            }
        }
    }
    // 4d) 后缀币种（直接复用单一权威表 `CJK_CURRENCY_SUFFIXES`，多字币种优先于单字 `元`）
    for &(suf, unit) in CJK_CURRENCY_SUFFIXES {
        if let Some(num_s) = work.strip_suffix(suf) {
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Currency(unit),
                });
            }
        }
    }
    // 4e) 中文/日文时长单位（如 `十四天`/`两周`/`2小时`/`两小时`/`2時間`/`30分钟`/`30分`/`45秒`）
    for (suf, dur) in [
        ("个星期", DurationUnit::Week),
        ("個星期", DurationUnit::Week),
        ("个礼拜", DurationUnit::Week),
        ("個禮拜", DurationUnit::Week),
        ("星期", DurationUnit::Week),
        ("礼拜", DurationUnit::Week),
        ("禮拜", DurationUnit::Week),
        ("週間", DurationUnit::Week),
        ("周", DurationUnit::Week),
        ("週", DurationUnit::Week),
        ("天", DurationUnit::Day),
        ("日", DurationUnit::Day),
        ("小时", DurationUnit::Hour),
        ("小時", DurationUnit::Hour),
        ("時間", DurationUnit::Hour),
        ("分钟", DurationUnit::Minute),
        ("分鐘", DurationUnit::Minute),
        ("分", DurationUnit::Minute),
        ("秒钟", DurationUnit::Second),
        ("秒鐘", DurationUnit::Second),
        ("秒", DurationUnit::Second),
    ] {
        if let Some(num_s) = work.strip_suffix(suf) {
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Duration(dur),
                });
            }
        }
    }
    // 4f) 中文 SI 计量单位：`250克` / `一千五百克` / `五公斤` / `二点五升`
    for (suf, si) in [
        ("毫克", SiUnit::Milligram),
        ("千克", SiUnit::Kilogram),
        ("公斤", SiUnit::Kilogram),
        ("克", SiUnit::Gram),
        ("毫米", SiUnit::Millimeter),
        ("厘米", SiUnit::Centimeter),
        ("公里", SiUnit::Kilometer),
        ("千米", SiUnit::Kilometer),
        ("米", SiUnit::Meter),
        ("毫升", SiUnit::Milliliter),
        ("升", SiUnit::Liter),
    ] {
        if let Some(num_s) = work.strip_suffix(suf) {
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Si(si),
                });
            }
        }
    }
    if let Some(v) = parse_cjk_decimal_e9(work) {
        return Some(ScalarNumericExpr::Quantity {
            comp,
            negative,
            value_e9: v,
            kind: QuantityKind::Plain,
        });
    }
    None
}

fn parse_korean_integer(s: &str) -> Option<i128> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if clean.is_empty() {
        return None;
    }
    if clean.chars().all(|c| c.is_ascii_digit() || c == ',') {
        let d: String = clean.chars().filter(|&c| c != ',').collect();
        return d.parse::<i128>().ok();
    }
    let chars: Vec<char> = clean.chars().collect();
    let mut total: i128 = 0;
    let mut section: i128 = 0;
    let mut current: Option<i128> = None;
    let mut saw_any = false;
    let mut idx = 0usize;
    while idx < chars.len() {
        let ch = chars[idx];
        if ch.is_ascii_digit() {
            if current.is_some() {
                return None;
            }
            let mut run_val: i128 = 0;
            while idx < chars.len() {
                if chars[idx].is_ascii_digit() {
                    run_val = run_val.checked_mul(10)?.checked_add((chars[idx] as u8 - b'0') as i128)?;
                    idx += 1;
                } else if chars[idx] == ',' {
                    idx += 1;
                } else {
                    break;
                }
            }
            current = Some(run_val);
            saw_any = true;
            continue;
        }
        let d_opt = match ch {
            '영' | '공' => Some(0i128),
            '일' => Some(1),
            '이' => Some(2),
            '삼' => Some(3),
            '사' => Some(4),
            '오' => Some(5),
            '육' | '륙' => Some(6),
            '칠' => Some(7),
            '팔' => Some(8),
            '구' => Some(9),
            _ => None,
        };
        if let Some(d) = d_opt {
            if current.is_some() {
                return None;
            }
            current = Some(d);
            saw_any = true;
            idx += 1;
            continue;
        }
        match ch {
            '십' => {
                section = section.checked_add(current.take().unwrap_or(1).checked_mul(10)?)?;
                saw_any = true;
            }
            '백' => {
                section = section.checked_add(current.take().unwrap_or(1).checked_mul(100)?)?;
                saw_any = true;
            }
            '천' => {
                section = section.checked_add(current.take().unwrap_or(1).checked_mul(1000)?)?;
                saw_any = true;
            }
            '만' => {
                let sv = section.checked_add(current.take().unwrap_or(0))?;
                let mv = if sv == 0 && !saw_any { 1 } else { sv };
                total = total.checked_add(mv.checked_mul(10_000)?)?;
                section = 0;
                saw_any = true;
            }
            '억' => {
                let sv = section.checked_add(current.take().unwrap_or(0))?;
                let mv = if sv == 0 && !saw_any { 1 } else { sv };
                total = total.checked_add(mv.checked_mul(100_000_000)?)?;
                section = 0;
                saw_any = true;
            }
            _ => return None,
        }
        idx += 1;
    }
    if !saw_any {
        return None;
    }
    total.checked_add(section)?.checked_add(current.unwrap_or(0))
}

fn parse_korean_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    let mut work = trimmed.trim();
    // 1) 韩语年份/年月/日期：`이천이십육년 십일월 이십팔일` / `2026년 11월 28일` / `2026년 11월` / `2026년`
    if let Some(yr_s) = work.strip_suffix('년') {
        if !yr_s.contains('월') && !yr_s.contains('일') {
            if let Some(y) = parse_korean_integer(yr_s) {
                if (1900..=2200).contains(&y) {
                    return Some(ScalarNumericExpr::YearOnly(y as u32));
                }
            }
        }
    }
    if work.contains('년') && work.ends_with('월') && !work.contains('일') {
        if let Some(yp) = work.find('년') {
            let y = parse_korean_integer(&work[..yp])?;
            let m_s = work[yp + '년'.len_utf8()..].trim_end_matches('월');
            let m = parse_korean_integer(m_s)?;
            if (1900..=2200).contains(&y) && (1..=12).contains(&m) {
                return Some(ScalarNumericExpr::YearMonth {
                    year: y as u32,
                    month: m as u32,
                });
            }
        }
    }
    if work.contains('월') && work.ends_with('일') {
        let body = work.trim_end_matches('일');
        let (year_opt, rest) = if let Some(yp) = body.find('년') {
            let y = parse_korean_integer(&body[..yp])?;
            if !(1900..=2200).contains(&y) {
                return None;
            }
            (Some(y as u32), body[yp + '년'.len_utf8()..].trim())
        } else {
            (None, body)
        };
        let mp = rest.find('월')?;
        let m = parse_korean_integer(&rest[..mp])?;
        let d = parse_korean_integer(&rest[mp + '월'.len_utf8()..])?;
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Some(ScalarNumericExpr::Date {
                year: year_opt,
                month: m as u32,
                day: d as u32,
                ambiguous_md: false,
            });
        }
    }
    // 1b) 韩语时钟时间：`15시` / `15시 15분` / `오후 3시 15분` / `오전 11시 45분 30초`（不误吞时长 `2시간`）
    if work.contains('시') && !work.contains("시간") {
        let mut tw = work;
        let mut pm: Option<bool> = None;
        if let Some(r) = tw.strip_prefix("오전") {
            pm = Some(false);
            tw = r.trim();
        } else if let Some(r) = tw.strip_prefix("오후") {
            pm = Some(true);
            tw = r.trim();
        }
        if let Some(sp) = tw.find('시') {
            if let Some(h) = parse_korean_integer(&tw[..sp]) {
                if (0..=23).contains(&h) {
                    let after_h = tw[sp + '시'.len_utf8()..].trim();
                    let min_opt: Option<(u8, Option<u8>)> = if after_h.is_empty() {
                        Some((0, None))
                    } else if after_h == "반" {
                        Some((30, None))
                    } else if let Some(fp) = after_h.find('분') {
                        parse_korean_integer(&after_h[..fp]).and_then(|mv| {
                            if !(0..=59).contains(&mv) {
                                return None;
                            }
                            let rem = after_h[fp + '분'.len_utf8()..].trim();
                            let s_opt = if rem.is_empty() {
                                Some(None)
                            } else if let Some(ss) = rem.strip_suffix('초') {
                                parse_korean_integer(ss).and_then(|sv| {
                                    if (0..=59).contains(&sv) { Some(Some(sv as u8)) } else { None }
                                })
                            } else {
                                None
                            }?;
                            Some((mv as u8, s_opt))
                        })
                    } else {
                        None
                    };
                    if let Some((minute, second)) = min_opt {
                        return Some(ScalarNumericExpr::Time {
                            hour: h as u8,
                            minute,
                            second,
                            pm,
                        });
                    }
                }
            }
        }
    }
    let (comp, after_comp) = strip_symbolic_comparator(work);
    work = after_comp;
    let mut negative = false;
    if comp != NumericComparator::PlusMinus {
        if let Some(r) = work.strip_prefix("마이너스").or_else(|| work.strip_prefix('-')).or_else(|| work.strip_prefix('−')) {
            negative = true;
            work = r.trim();
        } else if let Some(r) = work.strip_prefix("플러스").or_else(|| work.strip_prefix('+')) {
            work = r.trim();
        }
    }
    let parse_ko_dec = |s: &str| -> Option<i128> {
        let s = s.trim();
        if let Some(v) = parse_ascii_decimal_e9(s) {
            return Some(v);
        }
        for (sc, mult) in [('만', 10_000i128), ('억', 100_000_000)] {
            if let Some(head) = s.strip_suffix(sc) {
                if let Some(v) = parse_ascii_decimal_e9(head.trim()) {
                    return v.checked_mul(mult);
                }
            }
        }
        if let Some(p) = s.find('점') {
            let iv = parse_korean_integer(&s[..p])?;
            let fp = s[p + '점'.len_utf8()..].trim();
            if fp.is_empty() || fp.chars().count() > 9 {
                return None;
            }
            let mut fe9 = 0i128;
            let mut mult = NUM_SCALE / 10;
            for ch in fp.chars() {
                let d = parse_korean_integer(&ch.to_string())?;
                if !(0..=9).contains(&d) {
                    return None;
                }
                fe9 += d * mult;
                mult /= 10;
            }
            iv.checked_mul(NUM_SCALE)?.checked_add(fe9)
        } else {
            parse_korean_integer(s)?.checked_mul(NUM_SCALE)
        }
    };
    for (suf, kind) in [
        ("퍼센트", QuantityKind::Percent),
        ("%", QuantityKind::Percent),
        ("달러", QuantityKind::Currency(CurrencyUnit::Usd)),
        ("유로", QuantityKind::Currency(CurrencyUnit::Eur)),
        ("파운드", QuantityKind::Currency(CurrencyUnit::Gbp)),
        ("원", QuantityKind::Currency(CurrencyUnit::Krw)),
        ("엔", QuantityKind::Currency(CurrencyUnit::Jpy)),
        ("위안", QuantityKind::Currency(CurrencyUnit::Cny)),
        ("주", QuantityKind::Duration(DurationUnit::Week)),
        ("일", QuantityKind::Duration(DurationUnit::Day)),
        ("시간", QuantityKind::Duration(DurationUnit::Hour)),
        ("분", QuantityKind::Duration(DurationUnit::Minute)),
        ("초", QuantityKind::Duration(DurationUnit::Second)),
    ] {
        if let Some(num_s) = work.strip_suffix(suf) {
            if let Some(v) = parse_ko_dec(num_s) {
                return Some(ScalarNumericExpr::Quantity { comp, negative, value_e9: v, kind });
            }
        }
    }
    if let Some(v) = parse_ko_dec(work) {
        return Some(ScalarNumericExpr::Quantity { comp, negative, value_e9: v, kind: QuantityKind::Plain });
    }
    None
}

fn parse_month_name(tok: &str) -> Option<u32> {
    match tok {
        "jan" | "january" | "janvier" | "januar" | "enero" => Some(1),
        "feb" | "february" | "février" | "fevrier" | "februar" | "febrero" => Some(2),
        "mar" | "march" | "mars" | "märz" | "marz" | "marzo" => Some(3),
        "apr" | "april" | "avril" | "abril" => Some(4),
        "may" | "mai" | "mayo" => Some(5),
        "jun" | "june" | "juin" | "juni" | "junio" => Some(6),
        "jul" | "july" | "juillet" | "juli" | "julio" => Some(7),
        "aug" | "august" | "août" | "aout" | "agosto" => Some(8),
        "sep" | "sept" | "september" | "septembre" | "septiembre" => Some(9),
        "oct" | "october" | "octobre" | "oktober" | "octubre" => Some(10),
        "nov" | "november" | "novembre" | "noviembre" => Some(11),
        "dec" | "december" | "décembre" | "decembre" | "dezember" | "diciembre" => Some(12),
        _ => None,
    }
}

fn parse_ordinal_day(tok: &str) -> Option<u32> {
    if let Some(ord) = match tok {
        "first" | "1st" => Some(1),
        "second" | "2nd" => Some(2),
        "third" | "3rd" => Some(3),
        "fourth" => Some(4),
        "fifth" => Some(5),
        "sixth" => Some(6),
        "seventh" => Some(7),
        "eighth" => Some(8),
        "ninth" => Some(9),
        "tenth" => Some(10),
        "eleventh" => Some(11),
        "twelfth" => Some(12),
        "thirteenth" => Some(13),
        "fourteenth" => Some(14),
        "fifteenth" => Some(15),
        "sixteenth" => Some(16),
        "seventeenth" => Some(17),
        "eighteenth" => Some(18),
        "nineteenth" => Some(19),
        "twentieth" => Some(20),
        "twenty-first" => Some(21),
        "twenty-second" => Some(22),
        "twenty-third" => Some(23),
        "twenty-fourth" => Some(24),
        "twenty-fifth" => Some(25),
        "twenty-sixth" => Some(26),
        "twenty-seventh" => Some(27),
        "twenty-eighth" => Some(28),
        "twenty-ninth" => Some(29),
        "thirtieth" => Some(30),
        "thirty-first" => Some(31),
        _ => None,
    } {
        return Some(ord);
    }
    let clean = tok
        .trim_end_matches("st")
        .trim_end_matches("nd")
        .trim_end_matches("rd")
        .trim_end_matches("th")
        .trim_end_matches('.');
    if clean.is_empty() || !clean.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let d: u32 = clean.parse().ok()?;
    if (1..=31).contains(&d) { Some(d) } else { None }
}

/// 解析德语合写数词（如 `fünfundzwanzig` = 25、`einunddreißig` = 31、`zweihundert` = 200）。
fn parse_german_compound_number(w: &str) -> Option<i128> {
    let basic = |s: &str| -> Option<i128> {
        match s {
            "null" => Some(0),
            "ein" | "eins" | "eine" => Some(1),
            "zwei" => Some(2),
            "drei" => Some(3),
            "vier" => Some(4),
            "fünf" | "funf" => Some(5),
            "sechs" => Some(6),
            "sieben" => Some(7),
            "acht" => Some(8),
            "neun" => Some(9),
            "zehn" => Some(10),
            "elf" => Some(11),
            "zwölf" | "zwolf" => Some(12),
            "dreizehn" => Some(13),
            "vierzehn" => Some(14),
            "fünfzehn" | "funfzehn" => Some(15),
            "sechzehn" => Some(16),
            "siebzehn" => Some(17),
            "achtzehn" => Some(18),
            "neunzehn" => Some(19),
            "zwanzig" => Some(20),
            "dreißig" | "dreissig" => Some(30),
            "vierzig" => Some(40),
            "fünfzig" | "funfzig" => Some(50),
            "sechzig" => Some(60),
            "siebzig" => Some(70),
            "achtzig" => Some(80),
            "neunzig" => Some(90),
            _ => None,
        }
    };
    if let Some(v) = basic(w) {
        return Some(v);
    }
    if let Some(pos) = w.find("hundert") {
        let left = &w[..pos];
        let right = &w[pos + "hundert".len()..];
        let h_mult = if left.is_empty() { 1 } else { basic(left)? };
        if !(1..=9).contains(&h_mult) {
            return None;
        }
        let rem = if right.is_empty() { 0 } else { parse_german_compound_number(right)? };
        return Some(h_mult * 100 + rem);
    }
    if let Some(pos) = w.find("und") {
        let left = &w[..pos];
        let right = &w[pos + "und".len()..];
        let ones = basic(left)?;
        let tens = basic(right)?;
        if (1..=9).contains(&ones) && tens >= 20 && tens <= 90 && tens % 10 == 0 {
            return Some(tens + ones);
        }
    }
    None
}

/// 解析英/法/德/西拼写数词序列为整数。
pub(super) fn parse_latin_word_integer(tokens: &[&str]) -> Option<i128> {
    if tokens.is_empty() {
        return None;
    }
    let mut expanded: Vec<String> = Vec::new();
    for &t in tokens {
        if t.contains('-') {
            for part in t.split('-') {
                if !part.is_empty() {
                    expanded.push(part.to_string());
                }
            }
        } else {
            expanded.push(t.to_string());
        }
    }
    let mut total: i128 = 0;
    let mut current: i128 = 0;
    let mut saw_num = false;
    let mut prev_was_zero = false;
    let mut idx = 0usize;
    while idx < expanded.len() {
        let w = expanded[idx].as_str();
        // 法语 `quatre-vingt` / `quatre-vingts`（80）
        if w == "quatre" && expanded.get(idx + 1).is_some_and(|n| n == "vingt" || n == "vingts") {
            current = current.checked_add(80)?;
            saw_num = true;
            prev_was_zero = false;
            idx += 2;
            continue;
        }
        if matches!(w, "and" | "et" | "y" | "und") {
            if !saw_num {
                return None;
            }
            idx += 1;
            continue;
        }
        if let Some(val) = match w {
            "zero" | "zéro" | "cero" | "null" => Some(0i128),
            "one" | "a" | "un" | "une" | "uno" | "una" | "ein" | "eins" => Some(1),
            "two" | "deux" | "dos" | "zwei" => Some(2),
            "three" | "trois" | "tres" | "drei" => Some(3),
            "four" | "quatre" | "cuatro" | "vier" => Some(4),
            "five" | "cinq" | "cinco" | "fünf" => Some(5),
            "six" | "seis" | "sechs" => Some(6),
            "seven" | "sept" | "siete" | "sieben" => Some(7),
            "eight" | "huit" | "ocho" | "acht" => Some(8),
            "nine" | "neuf" | "nueve" | "neun" => Some(9),
            "ten" | "dix" | "diez" | "zehn" => Some(10),
            "eleven" | "onze" | "once" | "elf" => Some(11),
            "twelve" | "douze" | "doce" | "zwölf" => Some(12),
            "thirteen" | "treize" | "trece" => Some(13),
            "fourteen" | "quatorze" | "catorce" => Some(14),
            "fifteen" | "quinze" | "quince" => Some(15),
            "sixteen" | "seize" | "dieciséis" => Some(16),
            "seventeen" | "diecisiete" => Some(17),
            "eighteen" | "dieciocho" => Some(18),
            "nineteen" | "diecinueve" => Some(19),
            "twenty" | "vingt" | "veinte" | "zwanzig" => Some(20),
            "veintiuno" => Some(21),
            "veintidós" | "veintidos" => Some(22),
            "veintitrés" | "veintitres" => Some(23),
            "veinticuatro" => Some(24),
            "veinticinco" => Some(25),
            "veintiséis" | "veintiseis" => Some(26),
            "veintisiete" => Some(27),
            "veintiocho" => Some(28),
            "veintinueve" => Some(29),
            "thirty" | "trente" | "treinta" | "dreißig" => Some(30),
            "forty" | "quarante" | "cuarenta" | "vierzig" => Some(40),
            "fifty" | "cinquante" | "cincuenta" | "fünfzig" => Some(50),
            "sixty" | "soixante" | "sesenta" | "sechzig" => Some(60),
            "seventy" | "setenta" | "siebzig" => Some(70),
            "eighty" | "ochenta" | "achtzig" => Some(80),
            "ninety" | "noventa" | "neunzig" => Some(90),
            "doscientos" => Some(200),
            "trescientos" => Some(300),
            "cuatrocientos" => Some(400),
            "quinientos" => Some(500),
            "seiscientos" => Some(600),
            "setecientos" => Some(700),
            "ochocientos" => Some(800),
            "novecientos" => Some(900),
            _ => parse_german_compound_number(w),
        } {
            current = current.checked_add(val)?;
            saw_num = true;
            prev_was_zero = val == 0;
            idx += 1;
            continue;
        }
        match w {
            "hundred" | "cent" | "cents" | "cien" | "ciento" | "hundert" => {
                let mult = if current == 0 && !prev_was_zero { 1 } else { current };
                current = mult.checked_mul(100)?;
                saw_num = true;
                prev_was_zero = false;
            }
            "thousand" | "mille" | "mil" | "tausend" => {
                let mult = if current == 0 && !prev_was_zero { 1 } else { current };
                total = total.checked_add(mult.checked_mul(1_000)?)?;
                current = 0;
                saw_num = true;
                prev_was_zero = false;
            }
            "million" | "millions" | "millón" | "millones" | "millionen" => {
                let mult = if current == 0 && !prev_was_zero { 1 } else { current };
                total = total.checked_add(mult.checked_mul(1_000_000)?)?;
                current = 0;
                saw_num = true;
                prev_was_zero = false;
            }
            "billion" | "billions" => {
                let mult = if current == 0 && !prev_was_zero { 1 } else { current };
                total = total.checked_add(mult.checked_mul(1_000_000_000)?)?;
                current = 0;
                saw_num = true;
                prev_was_zero = false;
            }
            _ => return None,
        }
        idx += 1;
    }
    if !saw_num {
        return None;
    }
    total.checked_add(current)
}

/// 解析俄语纯数值/币种/百分比表达（支持纯拼写如 `двадцать пять долларов` 与数字混写如 `25 долларов` / `23,5 процента`）。
fn parse_russian_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    let low = trimmed.to_lowercase();
    let mut tokens: Vec<&str> = low
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':')))
        .filter(|w| !w.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let mut negative = false;
    if matches!(tokens[0], "минус" | "-" | "−") {
        negative = true;
        tokens.remove(0);
    } else if matches!(tokens[0], "плюс" | "+") {
        tokens.remove(0);
    }
    if tokens.is_empty() {
        return None;
    }
    let mut kind = QuantityKind::Plain;
    if let Some(&last) = tokens.last() {
        let detected = match last {
            "процент" | "процента" | "процентов" | "%" => Some(QuantityKind::Percent),
            "доллар" | "доллара" | "долларов" => Some(QuantityKind::Currency(CurrencyUnit::Usd)),
            "евро" => Some(QuantityKind::Currency(CurrencyUnit::Eur)),
            "рубль" | "рубля" | "рублей" => Some(QuantityKind::Currency(CurrencyUnit::Rub)),
            "фунт" | "фунта" | "фунтов" => Some(QuantityKind::Currency(CurrencyUnit::Gbp)),
            "иена" | "иены" | "иен" => Some(QuantityKind::Currency(CurrencyUnit::Jpy)),
            "юань" | "юаня" | "юаней" => Some(QuantityKind::Currency(CurrencyUnit::Cny)),
            "час" | "часа" | "часов" => Some(QuantityKind::Duration(DurationUnit::Hour)),
            "минута" | "минуты" | "минут" => Some(QuantityKind::Duration(DurationUnit::Minute)),
            "секунда" | "секунды" | "секунд" => Some(QuantityKind::Duration(DurationUnit::Second)),
            _ => None,
        };
        if let Some(k) = detected {
            kind = k;
            tokens.pop();
        }
    }
    if tokens.is_empty() {
        return None;
    }
    let joined_num = tokens.join(" ");
    if let Some(v) = parse_ascii_decimal_e9(&joined_num) {
        return Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: v, kind });
    }
    let mut total: i128 = 0;
    let mut current: i128 = 0;
    let mut saw_num = false;
    for &w in &tokens {
        let v_opt = match w {
            "ноль" | "нуль" => Some(0i128),
            "один" | "одна" | "одно" => Some(1),
            "два" | "две" => Some(2),
            "три" => Some(3),
            "четыре" => Some(4),
            "пять" => Some(5),
            "шесть" => Some(6),
            "семь" => Some(7),
            "восемь" => Some(8),
            "девять" => Some(9),
            "десять" => Some(10),
            "одиннадцать" => Some(11),
            "двенадцать" => Some(12),
            "тринадцать" => Some(13),
            "четырнадцать" => Some(14),
            "пятнадцать" => Some(15),
            "шестнадцать" => Some(16),
            "семнадцать" => Some(17),
            "восемнадцать" => Some(18),
            "девятнадцать" => Some(19),
            "двадцать" => Some(20),
            "тридцать" => Some(30),
            "сорок" => Some(40),
            "пятьдесят" => Some(50),
            "шестьдесят" => Some(60),
            "семьдесят" => Some(70),
            "восемьдесят" => Some(80),
            "девяносто" => Some(90),
            "сто" => Some(100),
            "двести" => Some(200),
            "триста" => Some(300),
            "четыреста" => Some(400),
            "пятьсот" => Some(500),
            "шестьсот" => Some(600),
            "семьсот" => Some(700),
            "восемьсот" => Some(800),
            "девятьсот" => Some(900),
            _ => None,
        };
        if let Some(v) = v_opt {
            current = current.checked_add(v)?;
            saw_num = true;
        } else if matches!(w, "тысяча" | "тысячи" | "тысяч") {
            let mult = if current == 0 { 1 } else { current };
            total = total.checked_add(mult.checked_mul(1_000)?)?;
            current = 0;
            saw_num = true;
        } else if matches!(w, "миллион" | "миллиона" | "миллионов") {
            let mult = if current == 0 { 1 } else { current };
            total = total.checked_add(mult.checked_mul(1_000_000)?)?;
            current = 0;
            saw_num = true;
        } else {
            return None;
        }
    }
    if !saw_num {
        return None;
    }
    let val = total.checked_add(current)?.checked_mul(NUM_SCALE)?;
    Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: val, kind })
}

/// 规范化阿拉伯语字符（去除音符/叠音/鼻音符、归一艾利夫并转换东阿拉伯数字 `٠..٩`），用于纯数值词法解析。
fn normalize_arabic_word(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let u = ch as u32;
        if matches!(u, 0x064B..=0x065F | 0x0670 | 0x0640) {
            continue;
        }
        match ch {
            'أ' | 'إ' | 'آ' => out.push('ا'),
            'ى' => out.push('ي'),
            '٠'..='٩' => out.push((b'0' + (ch as u32 - '٠' as u32) as u8) as char),
            '٫' => out.push('.'),
            '٬' => out.push(','),
            _ => out.push(ch),
        }
    }
    out
}

fn parse_arabic_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    let norm = normalize_arabic_word(trimmed);
    let mut tokens: Vec<String> = norm
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, '.' | ',' | '،' | '!' | '?' | ';' | ':')).to_string())
        .filter(|w| !w.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let mut negative = false;
    if matches!(tokens[0].as_str(), "سالب" | "ناقص" | "-" | "−") {
        negative = true;
        tokens.remove(0);
    }
    if tokens.is_empty() {
        return None;
    }
    let mut kind = QuantityKind::Plain;
    if tokens.len() >= 2 && tokens[tokens.len() - 2] == "في" && matches!(tokens[tokens.len() - 1].as_str(), "المئة" | "المائة") {
        kind = QuantityKind::Percent;
        tokens.pop();
        tokens.pop();
    } else if let Some(last) = tokens.last().map(String::as_str) {
        let detected = match last {
            "بالمئة" | "بالمائة" | "%" | "٪" => Some(QuantityKind::Percent),
            "دولار" | "دولارا" | "دولارات" => Some(QuantityKind::Currency(CurrencyUnit::Usd)),
            "يورو" => Some(QuantityKind::Currency(CurrencyUnit::Eur)),
            "جنيه" | "جنيها" | "جنيهات" => Some(QuantityKind::Currency(CurrencyUnit::Gbp)),
            "ين" | "ينا" => Some(QuantityKind::Currency(CurrencyUnit::Jpy)),
            "يوان" | "يوانا" => Some(QuantityKind::Currency(CurrencyUnit::Cny)),
            _ => None,
        };
        if let Some(k) = detected {
            kind = k;
            tokens.pop();
        }
    }
    if tokens.is_empty() {
        return None;
    }
    let joined_num = tokens.join(" ");
    if let Some(v) = parse_ascii_decimal_e9(&joined_num) {
        return Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: v, kind });
    }
    let mut total: i128 = 0;
    let mut current: i128 = 0;
    let mut saw_num = false;
    for raw in &tokens {
        let w = if saw_num && raw.starts_with('و') && raw.chars().count() >= 3 {
            &raw['و'.len_utf8()..]
        } else {
            raw.as_str()
        };
        if w == "و" {
            if !saw_num {
                return None;
            }
            continue;
        }
        if matches!(w, "مائة" | "مئة") {
            let mult = if current == 0 { 1 } else { current };
            current = mult.checked_mul(100)?;
            saw_num = true;
            continue;
        }
        let v_opt = match w {
            "صفر" => Some(0i128),
            "واحد" | "واحدة" | "احد" | "احدي" => Some(1),
            "اثنان" | "اثنين" | "اثنتان" | "اثنتين" | "اثنا" | "اثنتا" => Some(2),
            "ثلاث" | "ثلاثة" => Some(3),
            "اربع" | "اربعة" => Some(4),
            "خمس" | "خمسة" => Some(5),
            "ست" | "ستة" => Some(6),
            "سبع" | "سبعة" => Some(7),
            "ثمان" | "ثماني" | "ثمانية" => Some(8),
            "تسع" | "تسعة" => Some(9),
            "عشر" | "عشرة" => Some(10),
            "عشرون" | "عشرين" => Some(20),
            "ثلاثون" | "ثلاثين" => Some(30),
            "اربعون" | "اربعين" => Some(40),
            "خمسون" | "خمسين" => Some(50),
            "ستون" | "ستين" => Some(60),
            "سبعون" | "سبعين" => Some(70),
            "ثمانون" | "ثمانين" => Some(80),
            "تسعون" | "تسعين" => Some(90),
            "مئتان" | "مائتان" | "مئتين" | "مائتين" => Some(200),
            "ثلاثمائة" | "ثلاثمئة" => Some(300),
            "اربعمائة" | "اربعمئة" => Some(400),
            "خمسمائة" | "خمسمئة" => Some(500),
            "ستمائة" | "ستمئة" => Some(600),
            "سبعمائة" | "سبعمئة" => Some(700),
            "ثمانمائة" | "ثمانمئة" => Some(800),
            "تسعمائة" | "تسعمئة" => Some(900),
            _ => None,
        };
        if let Some(v) = v_opt {
            current = current.checked_add(v)?;
            saw_num = true;
        } else if matches!(w, "الف" | "الاف" | "الفين") {
            let mult = if w == "الفين" { 2 } else if current == 0 { 1 } else { current };
            total = total.checked_add(mult.checked_mul(1_000)?)?;
            current = 0;
            saw_num = true;
        } else if matches!(w, "مليون" | "ملايين") {
            let mult = if current == 0 { 1 } else { current };
            total = total.checked_add(mult.checked_mul(1_000_000)?)?;
            current = 0;
            saw_num = true;
        } else {
            return None;
        }
    }
    if !saw_num {
        return None;
    }
    let val = total.checked_add(current)?.checked_mul(NUM_SCALE)?;
    Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: val, kind })
}

/// 解析格式化阿拉伯数字/日期/年月/时间/币种/百分比/时长，以及英/法/德/西拼写数值表达。
fn parse_formatted_or_latin_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    // 1) 斜杠/短横/点号日期及年月：`2026-11-28` / `11/28/2026` / `28/11/2026` / `2026-11` / `11/2026` / `11/28`
    for sep in ['/', '-', '.'] {
        let parts: Vec<&str> = trimmed.split(sep).collect();
        if parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            let a: u32 = parts[0].parse().ok()?;
            let b: u32 = parts[1].parse().ok()?;
            let c: u32 = parts[2].parse().ok()?;
            if parts[0].len() == 4 && (1900..=2200).contains(&a) && (1..=12).contains(&b) && (1..=31).contains(&c) {
                return Some(ScalarNumericExpr::Date { year: Some(a), month: b, day: c, ambiguous_md: false });
            }
            if parts[2].len() == 4 && (1900..=2200).contains(&c) {
                if (1..=12).contains(&a) && (1..=31).contains(&b) {
                    return Some(ScalarNumericExpr::Date { year: Some(c), month: a, day: b, ambiguous_md: b <= 12 });
                }
                if (1..=31).contains(&a) && (1..=12).contains(&b) {
                    return Some(ScalarNumericExpr::Date { year: Some(c), month: b, day: a, ambiguous_md: false });
                }
            }
        } else if parts.len() == 2 && sep != '.' && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            let a: u32 = parts[0].parse().ok()?;
            let b: u32 = parts[1].parse().ok()?;
            if parts[0].len() == 4 && (1900..=2200).contains(&a) && (1..=12).contains(&b) {
                return Some(ScalarNumericExpr::YearMonth { year: a, month: b });
            }
            if parts[1].len() == 4 && (1900..=2200).contains(&b) && (1..=12).contains(&a) {
                return Some(ScalarNumericExpr::YearMonth { year: b, month: a });
            }
            if sep == '/' {
                if (1..=12).contains(&a) && (1..=31).contains(&b) {
                    return Some(ScalarNumericExpr::Date { year: None, month: a, day: b, ambiguous_md: b <= 12 });
                }
                if (1..=31).contains(&a) && (1..=12).contains(&b) {
                    return Some(ScalarNumericExpr::Date { year: None, month: b, day: a, ambiguous_md: false });
                }
            }
        }
    }
    // 2) 英文/欧语月份日期及年月（如 `November 28, 2026`、`Nov 28th, 2026`、`Nov 2026`、`November 2026`、`el veintiocho de noviembre de dos mil veintiséis`）
    {
        let low = trimmed.to_lowercase();
        let toks: Vec<&str> = low
            .split(|c: char| c.is_whitespace() || c == ',')
            .map(|w| w.trim_matches('.'))
            .filter(|w| !w.is_empty() && !matches!(*w, "de" | "del" | "the" | "of" | "el" | "la" | "le" | "den" | "am"))
            .collect();
        let parse_day_slice = |slice: &[&str]| -> Option<u32> {
            if slice.len() == 1 {
                if let Some(d) = parse_ordinal_day(slice[0]) {
                    return Some(d);
                }
            }
            let v = parse_latin_word_integer(slice)?;
            if (1..=31).contains(&v) { Some(v as u32) } else { None }
        };
        let parse_year_slice = |slice: &[&str]| -> Option<u32> {
            if slice.len() == 1 && slice[0].len() == 4 {
                if let Ok(y) = slice[0].parse::<u32>() {
                    if (1900..=2200).contains(&y) {
                        return Some(y);
                    }
                }
            }
            let v = parse_latin_word_integer(slice)?;
            if (1900..=2200).contains(&v) { Some(v as u32) } else { None }
        };
        if let Some(mi) = toks.iter().position(|t| parse_month_name(t).is_some()) {
            let m = parse_month_name(toks[mi])?;
            let before_m = &toks[..mi];
            let after_m = &toks[mi + 1..];
            // Case A: `Month Year` / `Month Day [Year]`
            if before_m.is_empty() && !after_m.is_empty() {
                if let Some(y) = parse_year_slice(after_m) {
                    return Some(ScalarNumericExpr::YearMonth { year: y, month: m });
                }
                if let Some(d) = parse_day_slice(after_m) {
                    return Some(ScalarNumericExpr::Date { year: None, month: m, day: d, ambiguous_md: false });
                }
                for split in 1..after_m.len() {
                    if let (Some(d), Some(y)) = (parse_day_slice(&after_m[..split]), parse_year_slice(&after_m[split..])) {
                        return Some(ScalarNumericExpr::Date { year: Some(y), month: m, day: d, ambiguous_md: false });
                    }
                }
            }
            // Case B: `Day Month [Year]`
            if !before_m.is_empty() {
                if let Some(d) = parse_day_slice(before_m) {
                    if after_m.is_empty() {
                        return Some(ScalarNumericExpr::Date { year: None, month: m, day: d, ambiguous_md: false });
                    }
                    if let Some(y) = parse_year_slice(after_m) {
                        return Some(ScalarNumericExpr::Date { year: Some(y), month: m, day: d, ambiguous_md: false });
                    }
                }
            }
        }
    }
    // 3) 时钟时间：`11:45` / `11:45 AM` / `3:15 PM` / `15:15:30` / `3 PM` / `9 AM` / `3 o'clock` / `three o'clock`
    {
        let low = trimmed.to_ascii_lowercase();
        let (time_part, pm) = if let Some(r) = low.strip_suffix("am").or_else(|| low.strip_suffix("a.m.")) {
            (r.trim(), Some(false))
        } else if let Some(r) = low.strip_suffix("pm").or_else(|| low.strip_suffix("p.m.")) {
            (r.trim(), Some(true))
        } else {
            (low.as_str(), None)
        };
        if let Some(oc_head) = time_part.strip_suffix("o'clock").or_else(|| time_part.strip_suffix("o’clock")) {
            let oc_head = oc_head.trim();
            let h_opt = if oc_head.chars().all(|c| c.is_ascii_digit()) {
                oc_head.parse::<u8>().ok()
            } else {
                let toks: Vec<&str> = oc_head.split_whitespace().collect();
                parse_latin_word_integer(&toks).and_then(|v| u8::try_from(v).ok())
            };
            if let Some(h) = h_opt {
                if (1..=12).contains(&h) {
                    return Some(ScalarNumericExpr::Time { hour: h, minute: 0, second: None, pm });
                }
            }
        }
        let parts: Vec<&str> = time_part.split(':').collect();
        if (parts.len() == 2 || parts.len() == 3) && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            let h: u8 = parts[0].parse().ok()?;
            let m: u8 = parts[1].parse().ok()?;
            let s: Option<u8> = if parts.len() == 3 { Some(parts[2].parse().ok()?) } else { None };
            if h <= 23 && m <= 59 && s.map_or(true, |sv| sv <= 59) {
                return Some(ScalarNumericExpr::Time { hour: h, minute: m, second: s, pm });
            }
        } else if pm.is_some() && !time_part.is_empty() && time_part.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(h) = time_part.parse::<u8>() {
                if (1..=12).contains(&h) {
                    return Some(ScalarNumericExpr::Time { hour: h, minute: 0, second: None, pm });
                }
            }
        }
    }

    // 4) 阿拉伯数字 + 比较符/符号/币种/百分比/计量/时长（仅在 work_buf 自身上用 strip_prefix/strip_suffix 切片，既兼容 `'K' → 'k'` 等 Unicode 折叠，又数学上杜绝字节边界 panic）
    {
        let work_buf = trimmed.to_lowercase();
        let mut work = work_buf.as_str();
        let mut negative = false;
        let mut parens_neg = false;
        if work.starts_with('(') && work.ends_with(')') && work.len() >= 3 {
            work = work[1..work.len() - 1].trim();
            if let Some(r) = work.strip_prefix('+') {
                work = r.trim();
            } else {
                negative = true;
                parens_neg = true;
                if let Some(r) = work.strip_prefix('-').or_else(|| work.strip_prefix('−')) {
                    work = r.trim();
                }
            }
        }
        let (comp, after_comp) = strip_symbolic_comparator(work);
        work = after_comp;
        if comp == NumericComparator::PlusMinus {
            negative = false;
        } else if !parens_neg && !negative {
            if let Some(r) = work.strip_prefix('-').or_else(|| work.strip_prefix('−')) {
                negative = true;
                work = r.trim();
            } else if let Some(r) = work.strip_prefix('+') {
                work = r.trim();
            }
        }
        let mut kind = QuantityKind::Plain;
        let mut minor_div: i128 = 1;
        let pref_currencies: &[(&str, CurrencyUnit)] = &[
            ("nt$", CurrencyUnit::Twd),
            ("twd", CurrencyUnit::Twd),
            ("nz$", CurrencyUnit::Nzd),
            ("nzd", CurrencyUnit::Nzd),
            ("us$", CurrencyUnit::Usd),
            ("usd", CurrencyUnit::Usd),
            ("au$", CurrencyUnit::Aud),
            ("aud", CurrencyUnit::Aud),
            ("a$", CurrencyUnit::Aud),
            ("ca$", CurrencyUnit::Cad),
            ("cad", CurrencyUnit::Cad),
            ("c$", CurrencyUnit::Cad),
            ("hk$", CurrencyUnit::Hkd),
            ("hkd", CurrencyUnit::Hkd),
            ("s$", CurrencyUnit::Sgd),
            ("sgd", CurrencyUnit::Sgd),
            ("r$", CurrencyUnit::Brl),
            ("brl", CurrencyUnit::Brl),
            ("eur", CurrencyUnit::Eur),
            ("gbp", CurrencyUnit::Gbp),
            ("cny", CurrencyUnit::Cny),
            ("rmb", CurrencyUnit::Cny),
            ("jpy", CurrencyUnit::Jpy),
            ("krw", CurrencyUnit::Krw),
            ("chf", CurrencyUnit::Chf),
            ("rub", CurrencyUnit::Rub),
            ("inr", CurrencyUnit::Inr),
            ("$", CurrencyUnit::GenericDollar),
            ("€", CurrencyUnit::Eur),
            ("£", CurrencyUnit::Gbp),
            ("¥", CurrencyUnit::CnyOrJpy),
            ("￥", CurrencyUnit::CnyOrJpy),
            ("₩", CurrencyUnit::Krw),
            ("₽", CurrencyUnit::Rub),
            ("₹", CurrencyUnit::Inr),
        ];
        for &(pref, unit) in pref_currencies {
            if let Some(rest) = work.strip_prefix(pref) {
                let rem = rest.trim();
                let sep_ok = pref.chars().any(|c| !c.is_ascii_alphabetic())
                    || rem.is_empty()
                    || !rem.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
                if sep_ok && !rem.is_empty() {
                    kind = QuantityKind::Currency(unit);
                    work = rem;
                    break;
                }
            }
        }
        if !negative && comp != NumericComparator::PlusMinus {
            if let Some(r) = work.strip_prefix('-').or_else(|| work.strip_prefix('−')) {
                negative = true;
                work = r.trim();
            }
        }
        if matches!(kind, QuantityKind::Plain) {
            let suf_kinds: &[(&str, QuantityKind, i128)] = &[
                ("%", QuantityKind::Percent, 1),
                ("％", QuantityKind::Percent, 1),
                ("percent", QuantityKind::Percent, 1),
                ("pct", QuantityKind::Percent, 1),
                ("prozent", QuantityKind::Percent, 1),
                ("pour cent", QuantityKind::Percent, 1),
                ("por ciento", QuantityKind::Percent, 1),
                ("new taiwan dollars", QuantityKind::Currency(CurrencyUnit::Twd), 1),
                ("new taiwan dollar", QuantityKind::Currency(CurrencyUnit::Twd), 1),
                ("taiwan dollars", QuantityKind::Currency(CurrencyUnit::Twd), 1),
                ("taiwan dollar", QuantityKind::Currency(CurrencyUnit::Twd), 1),
                ("new zealand dollars", QuantityKind::Currency(CurrencyUnit::Nzd), 1),
                ("new zealand dollar", QuantityKind::Currency(CurrencyUnit::Nzd), 1),
                ("singapore dollars", QuantityKind::Currency(CurrencyUnit::Sgd), 1),
                ("singapore dollar", QuantityKind::Currency(CurrencyUnit::Sgd), 1),
                ("australian dollars", QuantityKind::Currency(CurrencyUnit::Aud), 1),
                ("australian dollar", QuantityKind::Currency(CurrencyUnit::Aud), 1),
                ("canadian dollars", QuantityKind::Currency(CurrencyUnit::Cad), 1),
                ("canadian dollar", QuantityKind::Currency(CurrencyUnit::Cad), 1),
                ("hong kong dollars", QuantityKind::Currency(CurrencyUnit::Hkd), 1),
                ("hong kong dollar", QuantityKind::Currency(CurrencyUnit::Hkd), 1),
                ("swiss francs", QuantityKind::Currency(CurrencyUnit::Chf), 1),
                ("swiss franc", QuantityKind::Currency(CurrencyUnit::Chf), 1),
                ("francs", QuantityKind::Currency(CurrencyUnit::Chf), 1),
                ("franc", QuantityKind::Currency(CurrencyUnit::Chf), 1),
                ("usd", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("us dollars", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("us dollar", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("dollars", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("dollar", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("cents", QuantityKind::Currency(CurrencyUnit::Usd), 100),
                ("cent", QuantityKind::Currency(CurrencyUnit::Usd), 100),
                ("¢", QuantityKind::Currency(CurrencyUnit::Usd), 100),
                ("eur", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("euros", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("euro", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("gbp", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("pounds", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("pound", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("jpy", QuantityKind::Currency(CurrencyUnit::Jpy), 1),
                ("yen", QuantityKind::Currency(CurrencyUnit::Jpy), 1),
                ("cny", QuantityKind::Currency(CurrencyUnit::Cny), 1),
                ("rmb", QuantityKind::Currency(CurrencyUnit::Cny), 1),
                ("yuan", QuantityKind::Currency(CurrencyUnit::Cny), 1),
                ("krw", QuantityKind::Currency(CurrencyUnit::Krw), 1),
                ("won", QuantityKind::Currency(CurrencyUnit::Krw), 1),
                ("aud", QuantityKind::Currency(CurrencyUnit::Aud), 1),
                ("cad", QuantityKind::Currency(CurrencyUnit::Cad), 1),
                ("hkd", QuantityKind::Currency(CurrencyUnit::Hkd), 1),
                ("sgd", QuantityKind::Currency(CurrencyUnit::Sgd), 1),
                ("twd", QuantityKind::Currency(CurrencyUnit::Twd), 1),
                ("nzd", QuantityKind::Currency(CurrencyUnit::Nzd), 1),
                ("chf", QuantityKind::Currency(CurrencyUnit::Chf), 1),
                ("inr", QuantityKind::Currency(CurrencyUnit::Inr), 1),
                ("rupees", QuantityKind::Currency(CurrencyUnit::Inr), 1),
                ("rupee", QuantityKind::Currency(CurrencyUnit::Inr), 1),
                ("brl", QuantityKind::Currency(CurrencyUnit::Brl), 1),
                ("reais", QuantityKind::Currency(CurrencyUnit::Brl), 1),
                ("real", QuantityKind::Currency(CurrencyUnit::Brl), 1),
                ("rub", QuantityKind::Currency(CurrencyUnit::Rub), 1),
                ("rubles", QuantityKind::Currency(CurrencyUnit::Rub), 1),
                ("ruble", QuantityKind::Currency(CurrencyUnit::Rub), 1),
                ("roubles", QuantityKind::Currency(CurrencyUnit::Rub), 1),
                ("rouble", QuantityKind::Currency(CurrencyUnit::Rub), 1),
                ("$", QuantityKind::Currency(CurrencyUnit::GenericDollar), 1),
                ("€", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("£", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("¥", QuantityKind::Currency(CurrencyUnit::CnyOrJpy), 1),
                ("₽", QuantityKind::Currency(CurrencyUnit::Rub), 1),
                ("₹", QuantityKind::Currency(CurrencyUnit::Inr), 1),
                ("₩", QuantityKind::Currency(CurrencyUnit::Krw), 1),
                ("美分", QuantityKind::Currency(CurrencyUnit::Usd), 100),
                ("欧分", QuantityKind::Currency(CurrencyUnit::Eur), 100),
                ("歐分", QuantityKind::Currency(CurrencyUnit::Eur), 100),
                ("便士", QuantityKind::Currency(CurrencyUnit::Gbp), 100),
                ("weeks", QuantityKind::Duration(DurationUnit::Week), 1),
                ("week", QuantityKind::Duration(DurationUnit::Week), 1),
                ("wks", QuantityKind::Duration(DurationUnit::Week), 1),
                ("wk", QuantityKind::Duration(DurationUnit::Week), 1),
                ("days", QuantityKind::Duration(DurationUnit::Day), 1),
                ("day", QuantityKind::Duration(DurationUnit::Day), 1),
                ("hours", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("hour", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("hrs", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("hr", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("minutes", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("minute", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("mins", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("min", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("seconds", QuantityKind::Duration(DurationUnit::Second), 1),
                ("second", QuantityKind::Duration(DurationUnit::Second), 1),
                ("secs", QuantityKind::Duration(DurationUnit::Second), 1),
                ("sec", QuantityKind::Duration(DurationUnit::Second), 1),
                ("个星期", QuantityKind::Duration(DurationUnit::Week), 1),
                ("星期", QuantityKind::Duration(DurationUnit::Week), 1),
                ("周", QuantityKind::Duration(DurationUnit::Week), 1),
                ("週", QuantityKind::Duration(DurationUnit::Week), 1),
                ("天", QuantityKind::Duration(DurationUnit::Day), 1),
                ("小时", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("小時", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("時間", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("分钟", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("分鐘", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("分", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("秒", QuantityKind::Duration(DurationUnit::Second), 1),
                ("kilograms", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("kilogram", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("milligrams", QuantityKind::Si(SiUnit::Milligram), 1),
                ("milligram", QuantityKind::Si(SiUnit::Milligram), 1),
                ("grams", QuantityKind::Si(SiUnit::Gram), 1),
                ("gram", QuantityKind::Si(SiUnit::Gram), 1),
                ("kilometers", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("kilometer", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("kilometres", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("kilometre", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("centimeters", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("centimeter", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("centimetres", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("centimetre", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("millimeters", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("millimeter", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("millimetres", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("millimetre", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("meters", QuantityKind::Si(SiUnit::Meter), 1),
                ("meter", QuantityKind::Si(SiUnit::Meter), 1),
                ("metres", QuantityKind::Si(SiUnit::Meter), 1),
                ("metre", QuantityKind::Si(SiUnit::Meter), 1),
                ("milliliters", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("milliliter", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("millilitres", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("millilitre", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("liters", QuantityKind::Si(SiUnit::Liter), 1),
                ("liter", QuantityKind::Si(SiUnit::Liter), 1),
                ("litres", QuantityKind::Si(SiUnit::Liter), 1),
                ("litre", QuantityKind::Si(SiUnit::Liter), 1),
                ("毫克", QuantityKind::Si(SiUnit::Milligram), 1),
                ("千克", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("公斤", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("克", QuantityKind::Si(SiUnit::Gram), 1),
                ("毫米", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("厘米", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("千米", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("公里", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("米", QuantityKind::Si(SiUnit::Meter), 1),
                ("毫升", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("升", QuantityKind::Si(SiUnit::Liter), 1),
                ("kg", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("mg", QuantityKind::Si(SiUnit::Milligram), 1),
                ("g", QuantityKind::Si(SiUnit::Gram), 1),
                ("km", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("cm", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("mm", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("m", QuantityKind::Si(SiUnit::Meter), 1),
                ("ml", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("l", QuantityKind::Si(SiUnit::Liter), 1),
            ];
            for &(suf, sk, div) in suf_kinds {
                if let Some(rest) = work.strip_suffix(suf) {
                    let prefix_part = rest.trim();
                    if !prefix_part.is_empty() && prefix_part.chars().last().is_some_and(|c| c.is_ascii_digit()) {
                        kind = sk;
                        minor_div = div;
                        work = prefix_part;
                        break;
                    }
                }
            }
            if matches!(kind, QuantityKind::Plain) {
                for &(suf, unit) in CJK_CURRENCY_SUFFIXES {
                    if let Some(rest) = work.strip_suffix(suf) {
                        let prefix_part = rest.trim();
                        if !prefix_part.is_empty() && prefix_part.chars().last().is_some_and(|c| c.is_ascii_digit()) {
                            kind = QuantityKind::Currency(unit);
                            work = prefix_part;
                            break;
                        }
                    }
                }
            }
        }
        if let Some(v) = parse_ascii_decimal_e9(work) {
            return Some(ScalarNumericExpr::Quantity { comp, negative, value_e9: v / minor_div, kind });
        }
    }

    // 5) 拼写拉丁语数值/币种/百分比/计量/时长（如 `two hundred and thirty five thousand`、`twenty-five dollars and fifty cents`、`fifty US dollars`、`One litre`、`quatre-vingt-cinq pour cent`、`two hours`）
    {
        let low = trimmed.to_lowercase();
        let mut toks: Vec<&str> = low
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':')))
            .filter(|w| !w.is_empty())
            .collect();
        if toks.is_empty() {
            return None;
        }
        let mut negative = false;
        if matches!(toks[0], "negative" | "minus" | "menos" | "moins") {
            negative = true;
            toks.remove(0);
        } else if toks[0] == "plus" {
            toks.remove(0);
        }
        if toks.is_empty() {
            return None;
        }
        for (major_set, minor_set, unit) in [
            (&["dollar", "dollars", "dólares"][..], &["cent", "cents", "centavos"][..], CurrencyUnit::Usd),
            (&["euro", "euros"][..], &["cent", "cents", "centimes"][..], CurrencyUnit::Eur),
            (&["pound", "pounds"][..], &["pence", "penny"][..], CurrencyUnit::Gbp),
        ] {
            if let Some(mp) = toks.iter().position(|w| major_set.contains(w)) {
                let mut num_head = &toks[..mp];
                if unit == CurrencyUnit::Usd && num_head.last().is_some_and(|w| matches!(*w, "us" | "u.s")) {
                    num_head = &num_head[..num_head.len() - 1];
                }
                let major_v = parse_latin_word_integer(num_head)?;
                let mut rest = &toks[mp + 1..];
                if rest.is_empty() {
                    return Some(ScalarNumericExpr::Quantity {
                        comp: NumericComparator::Exact,
                        negative,
                        value_e9: major_v.checked_mul(NUM_SCALE)?,
                        kind: QuantityKind::Currency(unit),
                    });
                }
                if matches!(rest[0], "and" | "et" | "y" | "und") {
                    rest = &rest[1..];
                }
                if rest.len() >= 2 && minor_set.contains(rest.last()?) {
                    let minor_v = parse_latin_word_integer(&rest[..rest.len() - 1])?;
                    if (0..100).contains(&minor_v) {
                        let e9 = major_v.checked_mul(NUM_SCALE)?.checked_add(minor_v * (NUM_SCALE / 100))?;
                        return Some(ScalarNumericExpr::Quantity {
                            comp: NumericComparator::Exact,
                            negative,
                            value_e9: e9,
                            kind: QuantityKind::Currency(unit),
                        });
                    }
                }
                return None;
            }
        }
        // 独立辅币（如 `fifty cents` → `$0.50`、`one cent` → `$0.01`、`fifty pence` → `£0.50`；排除法语百位如 `mille cent`、`deux cents`）
        if toks.len() >= 2 {
            let last_tok = *toks.last()?;
            let head = &toks[..toks.len() - 1];
            let has_french_num = head.iter().any(|w| {
                matches!(
                    *w,
                    "un" | "une" | "deux" | "trois" | "quatre" | "cinq" | "sept" | "huit" | "neuf"
                        | "dix" | "onze" | "douze" | "vingt" | "trente" | "quarante" | "cinquante"
                        | "soixante" | "mille" | "et"
                )
            });
            let minor_unit = match last_tok {
                "cent" | "cents" if !has_french_num => Some(CurrencyUnit::Usd),
                "centime" | "centimes" => Some(CurrencyUnit::Eur),
                "penny" | "pence" => Some(CurrencyUnit::Gbp),
                _ => None,
            };
            if let Some(unit) = minor_unit {
                if let Some(mv) = parse_latin_word_integer(head) {
                    let valid_range = if last_tok == "cent" || last_tok == "penny" || last_tok == "centime" {
                        mv == 1
                    } else {
                        (1..=99).contains(&mv)
                    };
                    if valid_range {
                        return Some(ScalarNumericExpr::Quantity {
                            comp: NumericComparator::Exact,
                            negative,
                            value_e9: mv.checked_mul(NUM_SCALE / 100)?,
                            kind: QuantityKind::Currency(unit),
                        });
                    }
                }
            }
        }
        let mut kind = QuantityKind::Plain;
        if toks.len() >= 3 && matches!(
            (toks[toks.len() - 2], toks[toks.len() - 1]),
            ("pour", "cent") | ("por", "ciento") | ("per", "cent")
        ) {
            kind = QuantityKind::Percent;
            toks.pop();
            toks.pop();
        } else if toks.len() >= 2 {
            let k_opt = match *toks.last()? {
                "percent" | "prozent" | "percentage" => Some(QuantityKind::Percent),
                "dollar" | "dollars" => Some(QuantityKind::Currency(CurrencyUnit::Usd)),
                "euro" | "euros" => Some(QuantityKind::Currency(CurrencyUnit::Eur)),
                "pound" | "pounds" => Some(QuantityKind::Currency(CurrencyUnit::Gbp)),
                "yen" => Some(QuantityKind::Currency(CurrencyUnit::Jpy)),
                "yuan" => Some(QuantityKind::Currency(CurrencyUnit::Cny)),
                "won" => Some(QuantityKind::Currency(CurrencyUnit::Krw)),
                "week" | "weeks" | "wk" | "wks" => Some(QuantityKind::Duration(DurationUnit::Week)),
                "day" | "days" => Some(QuantityKind::Duration(DurationUnit::Day)),
                "hour" | "hours" | "hr" | "hrs" => Some(QuantityKind::Duration(DurationUnit::Hour)),
                "minute" | "minutes" | "min" | "mins" => Some(QuantityKind::Duration(DurationUnit::Minute)),
                "second" | "seconds" | "sec" | "secs" => Some(QuantityKind::Duration(DurationUnit::Second)),
                "gram" | "grams" | "g" => Some(QuantityKind::Si(SiUnit::Gram)),
                "kilogram" | "kilograms" | "kilo" | "kilos" | "kg" => Some(QuantityKind::Si(SiUnit::Kilogram)),
                "milligram" | "milligrams" | "mg" => Some(QuantityKind::Si(SiUnit::Milligram)),
                "meter" | "meters" | "metre" | "metres" | "m" => Some(QuantityKind::Si(SiUnit::Meter)),
                "centimeter" | "centimeters" | "centimetre" | "centimetres" | "cm" => Some(QuantityKind::Si(SiUnit::Centimeter)),
                "millimeter" | "millimeters" | "millimetre" | "millimetres" | "mm" => Some(QuantityKind::Si(SiUnit::Millimeter)),
                "kilometer" | "kilometers" | "kilometre" | "kilometres" | "km" => Some(QuantityKind::Si(SiUnit::Kilometer)),
                "liter" | "liters" | "litre" | "litres" | "l" => Some(QuantityKind::Si(SiUnit::Liter)),
                "milliliter" | "milliliters" | "millilitre" | "millilitres" | "ml" => Some(QuantityKind::Si(SiUnit::Milliliter)),
                _ => None,
            };
            if let Some(k) = k_opt {
                kind = k;
                toks.pop();
            }
        }
        if let Some(dp) = toks.iter().position(|w| matches!(*w, "point" | "dot" | "virgule" | "komma" | "coma")) {
            let iv = parse_latin_word_integer(&toks[..dp])?;
            let f_toks = &toks[dp + 1..];
            if f_toks.is_empty() || f_toks.len() > 9 {
                return None;
            }
            let mut fe9 = 0i128;
            let mut mult = NUM_SCALE / 10;
            for &ft in f_toks {
                let d = parse_latin_word_integer(&[ft])?;
                if !(0..=9).contains(&d) {
                    return None;
                }
                fe9 += d * mult;
                mult /= 10;
            }
            let e9 = iv.checked_mul(NUM_SCALE)?.checked_add(fe9)?;
            return Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: e9, kind });
        }
        if let Some(v) = parse_latin_word_integer(&toks) {
            return Some(ScalarNumericExpr::Quantity {
                comp: NumericComparator::Exact,
                negative,
                value_e9: v.checked_mul(NUM_SCALE)?,
                kind,
            });
        }
    }
    None
}

fn parse_single_numeric_or_date_core(trimmed: &str) -> Option<ScalarNumericExpr> {
    if trimmed.is_empty() {
        return None;
    }
    if let Some(expr) = parse_formatted_or_latin_pure_expr(trimmed) {
        return Some(expr);
    }
    let h = script_histogram(trimmed);
    if h.han > 0 || h.kana > 0 {
        if let Some(expr) = parse_cjk_pure_expr(trimmed) {
            return Some(expr);
        }
    }
    if h.hangul > 0 {
        if let Some(expr) = parse_korean_pure_expr(trimmed) {
            return Some(expr);
        }
    }
    if h.cyrillic > 0 {
        if let Some(expr) = parse_russian_pure_expr(trimmed) {
            return Some(expr);
        }
    }
    if h.arabic > 0 {
        if let Some(expr) = parse_arabic_pure_expr(trimmed) {
            return Some(expr);
        }
    }
    None
}

/// `[R7-P1-2 / R7-P2-1]` 解析单个纯数值/日期/时间表达式，并支持纯口语/书面上下界短语与数学符号等价映射
///（如 `不得超过百分之二十三点五` ↔ `≤23.5%` ↔ `Must not exceed 23.5%`、`至少五十美元` ↔ `≥ $50` ↔ `At least $50`、`≤12.5%` ↔ `不超过 12.5%`）；
/// 若含任何额外主体词或条件词（如 `退款不超过五十美元`、`每人限购三件`），剩余文本无法解析为纯数，严格返回 `None`。
fn parse_single_numeric_or_date_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    if let Some(expr) = parse_single_numeric_or_date_core(trimmed) {
        return Some(expr);
    }
    let t = trimmed.trim();
    // 1) 中文纯界限前缀 / 后缀（严禁消耗任何业务主体词）
    for (pref, c) in [
        ("不得超过", NumericComparator::Le),
        ("不得超過", NumericComparator::Le),
        ("不超过", NumericComparator::Le),
        ("不超過", NumericComparator::Le),
        ("不高于", NumericComparator::Le),
        ("不高於", NumericComparator::Le),
        ("至多", NumericComparator::Le),
        ("最多", NumericComparator::Le),
        ("不得低于", NumericComparator::Ge),
        ("不得低於", NumericComparator::Ge),
        ("不低于", NumericComparator::Ge),
        ("不低於", NumericComparator::Ge),
        ("不少于", NumericComparator::Ge),
        ("不少於", NumericComparator::Ge),
        ("至少", NumericComparator::Ge),
        ("低于", NumericComparator::Lt),
        ("低於", NumericComparator::Lt),
        ("少于", NumericComparator::Lt),
        ("少於", NumericComparator::Lt),
        ("小于", NumericComparator::Lt),
        ("小於", NumericComparator::Lt),
        ("超过", NumericComparator::Gt),
        ("超過", NumericComparator::Gt),
        ("大于", NumericComparator::Gt),
        ("大於", NumericComparator::Gt),
        ("高于", NumericComparator::Gt),
        ("高於", NumericComparator::Gt),
        ("正负", NumericComparator::PlusMinus),
        ("正負", NumericComparator::PlusMinus),
    ] {
        if let Some(rest) = t.strip_prefix(pref) {
            let rest = rest.trim();
            if let Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9, kind }) =
                parse_single_numeric_or_date_core(rest)
            {
                return Some(ScalarNumericExpr::Quantity {
                    comp: c,
                    negative: if c == NumericComparator::PlusMinus { false } else { negative },
                    value_e9,
                    kind,
                });
            }
        }
    }
    for (suf, c) in [
        ("以下", NumericComparator::SoftLe),
        ("以内", NumericComparator::SoftLe),
        ("以內", NumericComparator::SoftLe),
        ("以上", NumericComparator::SoftGe),
    ] {
        if let Some(rest) = t.strip_suffix(suf) {
            let rest = rest.trim();
            if let Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9, kind }) =
                parse_single_numeric_or_date_core(rest)
            {
                return Some(ScalarNumericExpr::Quantity { comp: c, negative, value_e9, kind });
            }
        }
    }
    // 2) 英文纯界限前缀 / 后缀（如 `Must not exceed 23.5%` / `At least $50` / `No more than 23.5%` / `Plus or minus 0.5%` / `Under $50` / `Over $50` / `Within 7 days`）
    let low = t.to_lowercase();
    for (pref, c) in [
        ("must not exceed ", NumericComparator::Le),
        ("should not exceed ", NumericComparator::Le),
        ("may not exceed ", NumericComparator::Le),
        ("not to exceed ", NumericComparator::Le),
        ("not exceed ", NumericComparator::Le),
        ("no more than ", NumericComparator::Le),
        ("at most ", NumericComparator::Le),
        ("up to ", NumericComparator::Le),
        ("maximum of ", NumericComparator::Le),
        ("maximum ", NumericComparator::Le),
        ("max ", NumericComparator::Le),
        ("must be at least ", NumericComparator::Ge),
        ("at least ", NumericComparator::Ge),
        ("no less than ", NumericComparator::Ge),
        ("not less than ", NumericComparator::Ge),
        ("minimum of ", NumericComparator::Ge),
        ("minimum ", NumericComparator::Ge),
        ("min ", NumericComparator::Ge),
        ("less than ", NumericComparator::Lt),
        ("fewer than ", NumericComparator::Lt),
        ("under ", NumericComparator::SoftLe),
        ("below ", NumericComparator::SoftLe),
        ("within ", NumericComparator::SoftLe),
        ("more than ", NumericComparator::Gt),
        ("greater than ", NumericComparator::Gt),
        ("above ", NumericComparator::SoftGe),
        ("over ", NumericComparator::SoftGe),
        ("plus or minus ", NumericComparator::PlusMinus),
        ("plus/minus ", NumericComparator::PlusMinus),
    ] {
        if let Some(rest) = low.strip_prefix(pref) {
            let rest = rest.trim();
            if let Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9, kind }) =
                parse_single_numeric_or_date_core(rest)
            {
                return Some(ScalarNumericExpr::Quantity {
                    comp: c,
                    negative: if c == NumericComparator::PlusMinus { false } else { negative },
                    value_e9,
                    kind,
                });
            }
        }
    }
    for (suf, c) in [
        (" or less", NumericComparator::Le),
        (" or fewer", NumericComparator::Le),
        (" or under", NumericComparator::Le),
        (" or more", NumericComparator::Ge),
        (" or above", NumericComparator::Ge),
        (" or over", NumericComparator::Ge),
    ] {
        if let Some(rest) = low.strip_suffix(suf) {
            let rest = rest.trim();
            if let Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9, kind }) =
                parse_single_numeric_or_date_core(rest)
            {
                return Some(ScalarNumericExpr::Quantity { comp: c, negative, value_e9, kind });
            }
        }
    }
    None
}

/// `[R7-P1-2 / QC-P1-2 / P1-8 / P3-1]` 将同格单值或复合报价+折扣拆分为规范独立片段列表
///（支持 `A$1 245.13 -10%`、`1 245,13€-10%`、`$1 245.13-10%`、`$12.50 -10.5%`、`$12.13 (-10%)`、`$12.13 / $1.00`）。
fn split_compound_numeric_tokens(trimmed: &str) -> Vec<String> {
    let raw_toks: Vec<&str> = trimmed
        .split(|c: char| c.is_whitespace() || c == '|')
        .filter(|s| !s.is_empty() && *s != "/")
        .collect();
    if raw_toks.is_empty() {
        return Vec::new();
    }
    fn is_curr_sym(ch: char) -> bool {
        "$€£¥₹₩₽฿₫₴₺₪₱₦¢".contains(ch)
    }
    let is_curr_tok = |s: &str| {
        let mut cs = s.chars();
        match (cs.next(), cs.next(), cs.next(), cs.next()) {
            (Some(c), None, None, None) => is_curr_sym(c),
            (Some(a), Some('$'), None, None) => a.is_ascii_uppercase(),
            (Some(a), Some(b), Some('$'), None) => a.is_ascii_uppercase() && b.is_ascii_uppercase(),
            _ => matches!(
                s.to_ascii_lowercase().as_str(),
                "usd" | "eur" | "gbp" | "cny" | "rmb" | "jpy" | "aud" | "cad" | "hkd" | "sgd"
                    | "twd" | "nzd" | "chf" | "rub" | "inr" | "brl"
            ),
        }
    };
    fn strip_leading_curr_prefix(s: &str) -> &str {
        let mut t = s.trim_start_matches(|c: char| "+-−≤≥±<>".contains(c)).trim_start();
        let bytes = t.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_uppercase() && bytes[1].is_ascii_uppercase() && bytes[2] == b'$' {
            t = &t[3..];
        } else if bytes.len() >= 2 && bytes[0].is_ascii_uppercase() && bytes[1] == b'$' {
            t = &t[2..];
        } else if let Some(first) = t.chars().next() {
            if is_curr_sym(first) {
                t = &t[first.len_utf8()..];
            }
        }
        t.trim_start_matches(|c: char| "+-−".contains(c) || c.is_whitespace())
    }
    fn strip_tight_discount_tail(s: &str) -> &str {
        if s.ends_with(')') {
            if let Some(op) = s.find('(') {
                if op >= 3 && (s[op..].contains('%') || s[op..].chars().any(is_curr_sym)) {
                    return &s[..op];
                }
            }
        }
        if let Some(sp) = s.find('/') {
            if sp >= 3 && (s[sp + 1..].ends_with('%') || s[sp + 1..].chars().any(is_curr_sym)) {
                return &s[..sp];
            }
        }
        for (idx, ch) in s.char_indices() {
            if idx >= 3 && matches!(ch, '-' | '+' | '−' | '±') {
                let tail = &s[idx..];
                if tail.ends_with('%') || tail.chars().any(is_curr_sym) {
                    return &s[..idx];
                }
            }
        }
        s
    }
    let is_sign_tok = |s: &str| matches!(s, "+" | "-" | "−" | "±" | "≤" | "≥" | "<" | ">" | "<=" | ">=");
    // 合并千位空格分组与游离币号/符号
    let mut merged: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < raw_toks.len() {
        let tok = raw_toks[i];
        // 千位空格合并（如 `1` + `245,13`、`A$1` + `245.13`、`$1` + `245.13-10%`、`1` + `245,13€-10%`）
        if let Some(last) = merged.last_mut() {
            let last_digits = strip_leading_curr_prefix(last);
            let mut last_groups = last_digits.split_whitespace();
            let first_g = last_groups.next().unwrap_or("");
            let last_ok = !first_g.is_empty()
                && first_g.len() <= 3
                && !first_g.starts_with('0')
                && first_g.chars().all(|c| c.is_ascii_digit())
                && !last_digits.contains('.')
                && !last_digits.contains(',')
                && !last_digits.contains('%')
                && last_groups.all(|g| g.len() == 3 && g.chars().all(|c| c.is_ascii_digit()));
            let tok_core = strip_tight_discount_tail(tok).trim_end_matches(is_curr_sym);
            let tok_ok = if let Some(sp) = tok_core.find(|c: char| c == '.' || c == ',') {
                let head = &tok_core[..sp];
                let tail = &tok_core[sp + 1..];
                head.len() == 3
                    && head.chars().all(|c| c.is_ascii_digit())
                    && !tail.is_empty()
                    && tail.chars().all(|c| c.is_ascii_digit())
            } else {
                tok_core.len() == 3 && tok_core.chars().all(|c| c.is_ascii_digit())
            };
            if last_ok && tok_ok {
                last.push(' ');
                last.push_str(tok);
                i += 1;
                continue;
            }
        }
        // 后置币号或 `%`
        if (is_curr_tok(tok) || tok == "%") && merged.last().is_some_and(|l| l.chars().last().is_some_and(|c| c.is_ascii_digit())) {
            let last = merged.last_mut().unwrap();
            if tok != "%" {
                last.push(' ');
            }
            last.push_str(tok);
            i += 1;
            continue;
        }
        // 前导游离符号/币号
        if (is_sign_tok(tok) || is_curr_tok(tok)) && i + 1 < raw_toks.len() {
            let mut combined = tok.to_string();
            let mut j = i + 1;
            while j < raw_toks.len() && (is_sign_tok(raw_toks[j]) || is_curr_tok(raw_toks[j])) {
                combined.push_str(raw_toks[j]);
                j += 1;
            }
            if j < raw_toks.len() {
                if is_curr_tok(raw_toks[j - 1]) && raw_toks[j - 1].chars().all(|c| c.is_ascii_alphabetic()) {
                    combined.push(' ');
                }
                combined.push_str(raw_toks[j]);
                merged.push(combined);
                i = j + 1;
                continue;
            }
        }
        merged.push(tok.to_string());
        i += 1;
    }
    // 拆分无空格紧连的 `$12.13-10%` / `12.13€-10%` / `1 245,13€-10%` / `$12.13(-10%)` / `$12.13/-10%`
    let mut parts: Vec<String> = Vec::new();
    for tok in merged {
        if tok.ends_with(')') {
            if let Some(op) = tok.find('(') {
                if op >= 2 {
                    let left = tok[..op].trim();
                    let right = tok[op..].trim();
                    if !left.is_empty() && right.contains('%') {
                        parts.push(left.to_string());
                        parts.push(right.to_string());
                        continue;
                    }
                }
            }
        }
        if let Some(sp) = tok.find('/') {
            if sp >= 2 && sp + 2 < tok.len() {
                let left = tok[..sp].trim();
                let right = tok[sp + 1..].trim();
                if (left.chars().any(is_curr_sym) || left.contains('%')) && (right.chars().any(is_curr_sym) || right.contains('%')) {
                    parts.push(left.to_string());
                    parts.push(right.to_string());
                    continue;
                }
            }
        }
        let mut split_at: Option<usize> = None;
        let char_pos: Vec<(usize, char)> = tok.char_indices().collect();
        if char_pos.len() >= 4 {
            for k in 2..(char_pos.len() - 1) {
                let (byte_i, ch) = char_pos[k];
                if !matches!(ch, '-' | '+' | '−' | '±') {
                    continue;
                }
                let prev_ch = char_pos[k - 1].1;
                let next_ch = char_pos[k + 1].1;
                if (prev_ch.is_ascii_digit() || is_curr_sym(prev_ch)) && (next_ch.is_ascii_digit() || is_curr_sym(next_ch)) {
                    let left = &tok[..byte_i];
                    let right = &tok[byte_i..];
                    if (left.chars().any(is_curr_sym) || left.ends_with('%')) && (right.chars().any(is_curr_sym) || right.ends_with('%')) {
                        split_at = Some(byte_i);
                        break;
                    }
                }
            }
        }
        if let Some(bp) = split_at {
            parts.push(tok[..bp].to_string());
            parts.push(tok[bp..].to_string());
        } else {
            parts.push(tok);
        }
    }
    parts
}

/// `[R7-P1-2]` 拆分同格复合报价+折扣/双币值单元格（如 `$12.13 -10%`、`A$1 245.13 -10%`、`$12.13-10%`、`$12.13 (-10%)`、`$12.13 / -10%`、`1 245,13 € -10%`、`$12.13 / $1.00`）。
fn parse_compound_numeric_expr(trimmed: &str) -> Option<ParsedNumericExpr> {
    let parts = split_compound_numeric_tokens(trimmed);
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut parsed = Vec::with_capacity(parts.len());
    for p in &parts {
        let sc = parse_single_numeric_or_date_core(p)?;
        match sc {
            ScalarNumericExpr::Quantity { kind, .. } if !matches!(kind, QuantityKind::Plain) => parsed.push(sc),
            _ => return None,
        }
    }
    Some(ParsedNumericExpr(ParsedNumericExprInner::Compound(parsed)))
}

/// `[QC-P1-2]` 按独立数值片段逐段检查币值小数位截断（`2 位小数 → 1 位小数`，如 `$12.50 → $12.5`、`A$12.50 → A$12.5`、`$12.50-10% → $12.5-10%`、`1 245,20 € → 1 245,2 €`），
/// 严防把同格百分比（如 `$12.50 -10.5%` 中的 `-10.5%`）误判为币值截断，并放行整元简写（`$50.00 → $50`）与书面语译文（`$12.50 → 12.5美元`）。
pub(super) fn has_currency_two_to_one_decimal_truncation(src: &str, dst: &str) -> bool {
    let extract_symbol_currency_frac_digits = |part: &str| -> Option<usize> {
        let sc = parse_single_numeric_or_date_core(part)?;
        if !matches!(sc, ScalarNumericExpr::Quantity { kind: QuantityKind::Currency(_), .. }) {
            return None;
        }
        // 仅对带货币符号（含 `A$`/`HK$`/`$`/`€`/`£`/`¥`/`₽` 等）的数值片段检查 2→1 小数位截断，放行中文/英文书面货币词
        if !part.chars().any(|c| "$€£¥￥₽₹₩".contains(c)) {
            return None;
        }
        let num_only = part.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != ',');
        let pos = num_only.rfind(|c: char| c == '.' || c == ',')?;
        let frac = &num_only[pos + 1..];
        if !frac.is_empty() && frac.chars().all(|c| c.is_ascii_digit()) {
            Some(frac.len())
        } else {
            None
        }
    };
    let s_parts = split_compound_numeric_tokens(src);
    let d_parts = split_compound_numeric_tokens(dst);
    if s_parts.is_empty() || s_parts.len() != d_parts.len() {
        return false;
    }
    for (sp, dp) in s_parts.iter().zip(d_parts.iter()) {
        if extract_symbol_currency_frac_digits(sp) == Some(2)
            && extract_symbol_currency_frac_digits(dp) == Some(1)
        {
            return true;
        }
    }
    false
}

/// 严格按语法解析整段纯数值/日期/年月/时间/币种/百分比/时长及其区间与复合报价表达
///（如 `≤12.5%`、`±0.5%`、`不得超过百分之二十三点五`、`二十到三十美元`、`$20–$30`、`$12.13 -10%`、`1 245,13 € -15%`）；
/// 只要原文含任何未识别限定词或动作（如 `退款不超过五十美元`、`满一百元减二十元`、`每人限购三件`、`Do not refund`、`退款金额：`），一律返回 `None`。
pub(super) fn parse_pure_numeric_or_date_expr(text: &str) -> Option<ParsedNumericExpr> {
    let trimmed = text
        .trim()
        .trim_end_matches(|c: char| matches!(c, '.' | '。' | '!' | '！' | ',' | '，' | ';' | '；'))
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(single) = parse_single_numeric_or_date_expr(trimmed) {
        return Some(ParsedNumericExpr(ParsedNumericExprInner::Single(single)));
    }
    // 尝试解析纯数值/时间/日期区间（支持 `–`/`—`/`~`/`～`/` - `/` to `/`至`/`到`/内部 `-`）
    let mut splits: Vec<(&str, &str)> = Vec::new();
    for sep in ["–", "—", "~", "～", " - ", " to ", " TO ", "至", "到"] {
        if let Some(pos) = trimmed.find(sep) {
            let lhs = trimmed[..pos].trim();
            let rhs = trimmed[pos + sep.len()..].trim();
            if !lhs.is_empty() && !rhs.is_empty() {
                splits.push((lhs, rhs));
            }
        }
    }
    if splits.is_empty() {
        for (pos, ch) in trimmed.char_indices() {
            if ch == '-' && pos > 0 && pos + 1 < trimmed.len() {
                let lhs = trimmed[..pos].trim();
                let rhs = trimmed[pos + 1..].trim();
                if !lhs.is_empty() && !rhs.is_empty() {
                    splits.push((lhs, rhs));
                }
            }
        }
    }
    for (lhs_s, rhs_s) in splits {
        let (Some(mut a), Some(mut b)) = (
            parse_single_numeric_or_date_core(lhs_s),
            parse_single_numeric_or_date_core(rhs_s),
        ) else {
            continue;
        };
        // 区间一侧省略单位时继承另一侧的币种/百分比/计量/时长单位（如 `二十到三十美元`、`百分之五十到六十`、`50–60%`、`$20–30`）
        if let (
            ScalarNumericExpr::Quantity { kind: ka, .. },
            ScalarNumericExpr::Quantity { kind: kb, .. },
        ) = (&mut a, &mut b)
        {
            if matches!(*ka, QuantityKind::Plain) && !matches!(*kb, QuantityKind::Plain) {
                *ka = *kb;
            } else if matches!(*kb, QuantityKind::Plain) && !matches!(*ka, QuantityKind::Plain) {
                *kb = *ka;
            }
        }
        let kinds_compatible = match (a, b) {
            (
                ScalarNumericExpr::Quantity { kind: QuantityKind::Currency(c1), .. },
                ScalarNumericExpr::Quantity { kind: QuantityKind::Currency(c2), .. },
            ) => c1.symmetric_compatible(c2),
            (
                ScalarNumericExpr::Quantity { kind: k1, .. },
                ScalarNumericExpr::Quantity { kind: k2, .. },
            ) => k1.matches(k2),
            (ScalarNumericExpr::Time { .. }, ScalarNumericExpr::Time { .. })
            | (ScalarNumericExpr::Date { .. }, ScalarNumericExpr::Date { .. })
            | (ScalarNumericExpr::YearMonth { .. }, ScalarNumericExpr::YearMonth { .. })
            | (ScalarNumericExpr::YearOnly(_), ScalarNumericExpr::YearOnly(_)) => true,
            _ => false,
        };
        if kinds_compatible {
            return Some(ParsedNumericExpr(ParsedNumericExprInner::Range(a, b)));
        }
    }
    if let Some(compound) = parse_compound_numeric_expr(trimmed) {
        return Some(compound);
    }
    None
}

/// 判断译文是否仅剩孤立的数字/日期/金额/时间短片（如 `2026`、`11/28/2026`、`Nov 28, 2026`、`$25.50`、`USD 25.50`、`25.50 美元`、`23.5%`、`−12.5%`）。
pub(super) fn is_bare_numeric_or_date_reply(dst: &str) -> bool {
    let trimmed = dst.trim();
    if trimmed.is_empty() || !trimmed.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let mut latin_tokens = 0usize;
    let mut han_tokens = 0usize;
    let mut total_alpha_chars = 0usize;
    let mut cur_latin = String::new();
    let mut cur_han = String::new();
    let flush_latin = |buf: &mut String, count: &mut usize, alpha_chars: &mut usize| -> bool {
        if buf.is_empty() {
            return true;
        }
        let low = buf.to_ascii_lowercase();
        *alpha_chars += low.chars().count();
        buf.clear();
        *count += 1;
        matches!(
            low.as_str(),
            "jan" | "january" | "feb" | "february" | "mar" | "march" | "apr" | "april"
                | "may" | "jun" | "june" | "jul" | "july" | "aug" | "august" | "sep" | "sept"
                | "september" | "oct" | "october" | "nov" | "november" | "dec" | "december"
                | "am" | "pm" | "utc" | "gmt" | "usd" | "eur" | "gbp" | "cny" | "rmb" | "jpy"
                | "krw" | "aud" | "cad" | "hkd" | "sgd" | "twd" | "nzd" | "brl" | "rub" | "inr" | "chf"
                | "dollar" | "dollars" | "cent" | "cents" | "euro" | "euros" | "pound" | "pounds"
                | "yen" | "yuan" | "won" | "rupee" | "rupees" | "ruble" | "rubles" | "rouble" | "roubles"
                | "franc" | "francs" | "real" | "reais" | "st" | "nd" | "rd" | "th" | "hr" | "hrs" | "hour" | "hours"
                | "min" | "mins" | "minute" | "minutes" | "sec" | "secs" | "second" | "seconds"
                | "day" | "days" | "wk" | "wks" | "week" | "weeks"
                | "percent" | "pct" | "kg" | "g" | "mg" | "gram" | "grams" | "kilogram" | "kilograms"
                | "km" | "m" | "cm" | "mm" | "meter" | "meters" | "metre" | "metres"
                | "ml" | "l" | "liter" | "liters" | "litre" | "litres" | "milliliter" | "milliliters"
        )
    };
    let flush_han = |buf: &mut String, count: &mut usize, alpha_chars: &mut usize| -> bool {
        if buf.is_empty() {
            return true;
        }
        *alpha_chars += buf.chars().count();
        let ok = buf.chars().all(|c| {
            "年月日号號天时時分秒点點上下午早晚周週星期美元美分美金欧元歐英镑鎊日元円韩韓港币幣人民币元块塊圆圓角毛整正克升米千毫厘公新台臺坡澳加拿利亚亞大西蘭兰纽紐瑞士法郎卢盧布比雷尔爾"
                .contains(c)
        });
        buf.clear();
        *count += 1;
        ok
    };
    let mut simple_ok = true;
    for ch in trimmed.chars() {
        if ch.is_ascii_alphabetic() {
            if !flush_han(&mut cur_han, &mut han_tokens, &mut total_alpha_chars) {
                simple_ok = false;
                break;
            }
            cur_latin.push(ch);
        } else if is_han_char(ch) {
            if !flush_latin(&mut cur_latin, &mut latin_tokens, &mut total_alpha_chars) {
                simple_ok = false;
                break;
            }
            cur_han.push(ch);
        } else if matches!(ch, '원' | '엔' | '년' | '월' | '일' | '시' | '분' | '초') {
            if !flush_latin(&mut cur_latin, &mut latin_tokens, &mut total_alpha_chars)
                || !flush_han(&mut cur_han, &mut han_tokens, &mut total_alpha_chars)
            {
                simple_ok = false;
                break;
            }
            han_tokens += 1;
            total_alpha_chars += 1;
        } else if ch == '$'
            && !cur_latin.is_empty()
            && cur_latin.len() <= 2
            && cur_latin.chars().all(|c| c.is_ascii_uppercase())
            && matches!(cur_latin.as_str(), "A" | "C" | "S" | "R" | "US" | "AU" | "CA" | "HK" | "NZ" | "NT")
        {
            // `[QC-P1-8]` 兼容带 1..=2 大写字母前缀的美元/比索币号（`A$50`、`C$50`、`HK$45.00`、`US$12.50`）
            total_alpha_chars += cur_latin.len();
            latin_tokens += 1;
            cur_latin.clear();
        } else if ch.is_alphabetic() {
            simple_ok = false;
            break;
        } else {
            if !flush_latin(&mut cur_latin, &mut latin_tokens, &mut total_alpha_chars)
                || !flush_han(&mut cur_han, &mut han_tokens, &mut total_alpha_chars)
            {
                simple_ok = false;
                break;
            }
        }
    }
    if simple_ok
        && flush_latin(&mut cur_latin, &mut latin_tokens, &mut total_alpha_chars)
        && flush_han(&mut cur_han, &mut han_tokens, &mut total_alpha_chars)
        && latin_tokens <= 3
        && han_tokens <= 6
        && (latin_tokens + han_tokens) <= 6
        && total_alpha_chars <= 14
    {
        return true;
    }
    // `[R8-QC-P1-3]` 兼容含多词外文币种名的纯货币回复（如 `500 New Taiwan dollars`、`50 New Zealand dollars`、`50 US dollars`、`100 Swiss francs`），
    // 严格复用 `parse_single_numeric_or_date_core` 仅放行精确纯货币结构，绝不吞掉带比较词的正文如 `Must not exceed $50`。
    let clean = trimmed
        .trim_end_matches(|c: char| matches!(c, '.' | '。' | '!' | '！' | ',' | '，' | ';' | '；'))
        .trim();
    matches!(
        parse_single_numeric_or_date_core(clean),
        Some(ScalarNumericExpr::Quantity { kind: QuantityKind::Currency(_), .. })
    )
}

/// 针对纯数值/日期/金额译文检查目标语脚本一致性：
/// - 拉丁目标语（如 `en`/`fr`/`de`）残留汉字或非拉丁字（如 `二十五美元五十美分 → 25.50 美元`）判未译；
/// - 非汉字非拉丁目标语（如 `ko`/`ru`/`uk`/`ar`/`th`）残留汉字（如 `25.50 美元` / `2026年11月28日`）判未译；
/// - 非拉丁目标语（如 `zh`/`ja`/`ko`）出现未译英文货币/月份拼写词（如 `25.50 dollars` / `November 28, 2026`，放行国际缩写 `USD`/`AM`/`PM`/`kg`）判未译。
pub(super) fn bare_numeric_reply_wrong_script(dst: &str, dst_hist: &ScriptHistogram, target_code: &str, is_echo: bool) -> bool {
    let target_is_latin = !matches!(
        target_code,
        "zh" | "zh-Hant" | "ja" | "ko" | "ru" | "uk" | "ar" | "he" | "th" | "hi" | "el"
    );
    if target_is_latin {
        return dst_hist.han >= 1 || dst_hist.non_latin_foreign() >= 1;
    }
    if !matches!(target_code, "zh" | "zh-Hant" | "ja") && dst_hist.han >= 1 {
        // 保留既有短年份回显豁免（如 `2026年 → 2026年` 译往 `ru`/`uk`），但拦截非回显残留（`二〇二六年 → 2026年`）及所有币种/其他单汉字残留（`100元 → 100元` 译往 `ko`）
        if !(is_echo && dst_hist.han == 1 && dst.trim().ends_with('年')) {
            return true;
        }
    }
    if dst_hist.latin > 0 {
        for raw in dst.split(|c: char| !c.is_ascii_alphabetic()) {
            if raw.is_empty() {
                continue;
            }
            let low = raw.to_ascii_lowercase();
            if matches!(
                low.as_str(),
                "dollar" | "dollars" | "cent" | "cents" | "euro" | "euros" | "pound" | "pounds"
                    | "yen" | "yuan" | "won" | "rupee" | "rupees" | "ruble" | "rubles" | "rouble" | "roubles"
                    | "franc" | "francs" | "real" | "reais"
                    | "january" | "february" | "march" | "april" | "june" | "july" | "august"
                    | "september" | "october" | "november" | "december" | "percent"
            ) {
                return true;
            }
        }
    }
    false
}
