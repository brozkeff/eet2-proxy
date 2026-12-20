use anyhow::{Result, ensure};
use quick_xml::{
    Writer,
    events::{BytesEnd, BytesStart, Event},
};
use serde::Deserialize;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

pub(crate) const NS: &str = "http://fs.gov.cz/eet/schema/v4";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Params {
    pub data: Sale,
    #[serde(default = "first_submission")]
    first_submission: bool,
}

fn first_submission() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Sale {
    pub eic_popl: String,
    eic_poverujiciho: Option<String>,
    povereni_vice_popl: Option<bool>,
    id_jednotky: u32,
    id_pokl: String,
    porad_cis: String,
    dat_trzby: String,
    celk_trzba: String,
    urceno_cerp_zuct: Option<String>,
    cerp_zuct: Option<String>,
}

pub(crate) fn valid_eic(text: &str) -> bool {
    text.strip_prefix("CZ")
        .is_some_and(|number| (8..=10).contains(&number.len()) && digits(number))
}

fn digits(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_digit())
}

fn valid_label(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".,:;/#-_ ".contains(&byte))
}

fn valid_amount(text: &str) -> bool {
    let (negative, amount) = match text.strip_prefix('-') {
        Some(amount) => (true, amount),
        None => (false, text),
    };
    let Some((whole, fraction)) = amount.split_once('.') else {
        return false;
    };
    (1..=8).contains(&whole.len())
        && digits(whole)
        && (whole.len() == 1 || !whole.starts_with('0'))
        && fraction.len() == 2
        && digits(fraction)
        && !(negative && whole == "0" && fraction == "00")
}

fn valid_timestamp(text: &str) -> bool {
    let Some((clock, offset)) = text.as_bytes().split_at_checked(19) else {
        return false;
    };
    let has_offset = offset == b"Z"
        || matches!(offset, [b'+' | b'-', h1, h2, b':', m1, m2]
            if [h1, h2, m1, m2].into_iter().all(u8::is_ascii_digit));
    has_offset && clock[10] == b'T' && OffsetDateTime::parse(text, &Rfc3339).is_ok()
}

impl Params {
    pub(crate) fn validate(&self, signing_eic: &str) -> Result<()> {
        let data = &self.data;
        ensure!(
            data.eic_popl == signing_eic,
            "eic_popl must match the signing certificate"
        );
        ensure!(
            data.eic_poverujiciho.as_deref().is_none_or(valid_eic),
            "invalid eic_poverujiciho"
        );
        ensure!(
            (1..=999_999_999).contains(&data.id_jednotky),
            "invalid id_jednotky"
        );
        ensure!(valid_label(&data.id_pokl, 20), "invalid id_pokl");
        ensure!(valid_label(&data.porad_cis, 25), "invalid porad_cis");
        ensure!(valid_timestamp(&data.dat_trzby), "invalid dat_trzby");
        ensure!(valid_amount(&data.celk_trzba), "invalid celk_trzba");
        ensure!(
            data.urceno_cerp_zuct.as_deref().is_none_or(valid_amount),
            "invalid urceno_cerp_zuct"
        );
        ensure!(
            data.cerp_zuct.as_deref().is_none_or(valid_amount),
            "invalid cerp_zuct"
        );
        Ok(())
    }

    pub(crate) fn xml(&self, uuid: Uuid, sent_at: &str, verify: bool) -> Result<String> {
        let data = &self.data;
        let mut xml = Writer::new(Vec::new());
        xml.write_event(Event::Start(BytesStart::new("eet:Trzba")))?;

        let mut header = BytesStart::new("eet:Hlavicka");
        header.push_attribute(("uuid_zpravy", uuid.to_string().as_str()));
        header.push_attribute(("dat_odesl", sent_at));
        header.push_attribute((
            "prvni_zaslani",
            if self.first_submission {
                "true"
            } else {
                "false"
            },
        ));
        if verify {
            header.push_attribute(("overeni", "true"));
        }
        xml.write_event(Event::Empty(header))?;

        let mut sale = BytesStart::new("eet:Data");
        sale.push_attribute(("eic_popl", data.eic_popl.as_str()));
        sale.push_attribute(("id_jednotky", data.id_jednotky.to_string().as_str()));
        sale.push_attribute(("id_pokl", data.id_pokl.as_str()));
        sale.push_attribute(("porad_cis", data.porad_cis.as_str()));
        sale.push_attribute(("dat_trzby", data.dat_trzby.as_str()));
        sale.push_attribute(("celk_trzba", data.celk_trzba.as_str()));
        if let Some(value) = data.povereni_vice_popl {
            sale.push_attribute(("povereni_vice_popl", if value { "true" } else { "false" }));
        }
        for (field, value) in [
            ("eic_poverujiciho", &data.eic_poverujiciho),
            ("urceno_cerp_zuct", &data.urceno_cerp_zuct),
            ("cerp_zuct", &data.cerp_zuct),
        ] {
            if let Some(value) = value {
                sale.push_attribute((field, value.as_str()));
            }
        }
        xml.write_event(Event::Empty(sale))?;
        xml.write_event(Event::End(BytesEnd::new("eet:Trzba")))?;
        Ok(String::from_utf8(xml.into_inner())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_decimal_and_timestamp_formats() {
        for amount in ["0.00", "-0.01", "-99999999.99", "1234.50"] {
            assert!(valid_amount(amount), "{amount}");
        }
        for amount in ["", "-0.00", "01.00", "+1.00", "100000000.00", "1.1", "1e2"] {
            assert!(!valid_amount(amount), "{amount}");
        }
        assert!(valid_timestamp("2026-12-19T12:30:01+01:00"));
        assert!(!valid_timestamp("2026-12-19T12:30:01.123Z"));
        assert!(!valid_timestamp("2026-02-29T12:30:01Z"));
    }
}
