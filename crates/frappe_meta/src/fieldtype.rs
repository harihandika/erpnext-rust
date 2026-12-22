//! Tipe field DocType (FRM-02-003).
//!
//! Daftar diambil dari `frappe/model/__init__.py` (`data_fieldtypes` dan `no_value_fields`).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! field_types {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        /// Tipe field Frappe. Nama yang tidak dikenal disimpan apa adanya di [`FieldType::Other`].
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub enum FieldType {
            $(
                #[doc = concat!("`", $name, "`")]
                $variant,
            )+
            /// Tipe yang tidak dikenal parser ini.
            Other(String),
        }

        impl FieldType {
            /// Semua tipe yang dikenal, dalam urutan definisi.
            pub const KNOWN: &'static [FieldType] = &[$(FieldType::$variant),+];

            /// Nama tipe seperti tertulis di JSON DocType.
            pub fn as_str(&self) -> &str {
                match self {
                    $(FieldType::$variant => $name,)+
                    FieldType::Other(s) => s.as_str(),
                }
            }

            /// Membaca nama tipe dari JSON DocType.
            pub fn from_name(name: &str) -> FieldType {
                match name {
                    $($name => FieldType::$variant,)+
                    other => FieldType::Other(other.to_string()),
                }
            }
        }
    };
}

field_types! {
    // data_fieldtypes
    Currency => "Currency",
    Int => "Int",
    LongInt => "Long Int",
    Float => "Float",
    Percent => "Percent",
    Check => "Check",
    SmallText => "Small Text",
    LongText => "Long Text",
    Code => "Code",
    TextEditor => "Text Editor",
    MarkdownEditor => "Markdown Editor",
    HtmlEditor => "HTML Editor",
    Date => "Date",
    Datetime => "Datetime",
    Time => "Time",
    Text => "Text",
    Data => "Data",
    Link => "Link",
    DynamicLink => "Dynamic Link",
    Password => "Password",
    Select => "Select",
    Rating => "Rating",
    ReadOnly => "Read Only",
    Attach => "Attach",
    AttachImage => "Attach Image",
    Signature => "Signature",
    Color => "Color",
    Barcode => "Barcode",
    Geolocation => "Geolocation",
    Duration => "Duration",
    Icon => "Icon",
    Phone => "Phone",
    Autocomplete => "Autocomplete",
    Json => "JSON",
    // no_value_fields
    SectionBreak => "Section Break",
    ColumnBreak => "Column Break",
    TabBreak => "Tab Break",
    AttachmentGallery => "Attachment Gallery",
    Html => "HTML",
    Table => "Table",
    TableMultiSelect => "Table MultiSelect",
    Button => "Button",
    Image => "Image",
    Fold => "Fold",
    Heading => "Heading",
    VueComponent => "Vue Component",
}

impl FieldType {
    /// Field tanpa kolom database (`no_value_fields`), termasuk tabel anak.
    pub fn is_no_value(&self) -> bool {
        matches!(
            self,
            FieldType::SectionBreak
                | FieldType::ColumnBreak
                | FieldType::TabBreak
                | FieldType::AttachmentGallery
                | FieldType::Html
                | FieldType::Table
                | FieldType::TableMultiSelect
                | FieldType::Button
                | FieldType::Image
                | FieldType::Fold
                | FieldType::Heading
                | FieldType::VueComponent
        )
    }

    /// Field yang hanya untuk tata letak form (`display_fieldtypes`).
    pub fn is_display(&self) -> bool {
        self.is_no_value() && !self.is_table()
    }

    /// `Table` atau `Table MultiSelect` (`table_fields`).
    pub fn is_table(&self) -> bool {
        matches!(self, FieldType::Table | FieldType::TableMultiSelect)
    }

    /// `numeric_fieldtypes`: Currency, Int, Long Int, Float, Percent, Check.
    pub fn is_numeric(&self) -> bool {
        matches!(
            self,
            FieldType::Currency
                | FieldType::Int
                | FieldType::LongInt
                | FieldType::Float
                | FieldType::Percent
                | FieldType::Check
        )
    }

    /// `float_like_fields`: Float, Currency, Percent. Nilainya dibulatkan dengan presisi field.
    pub fn is_float_like(&self) -> bool {
        matches!(self, FieldType::Float | FieldType::Currency | FieldType::Percent)
    }

    /// `datetime_fields`: Date, Datetime, Time.
    pub fn is_datetime(&self) -> bool {
        matches!(self, FieldType::Date | FieldType::Datetime | FieldType::Time)
    }

    /// `attachment_fieldtypes`: Attach, Attach Image.
    pub fn is_attachment(&self) -> bool {
        matches!(self, FieldType::Attach | FieldType::AttachImage)
    }

    /// Field yang menyimpan nilai di kolom database.
    pub fn stores_value(&self) -> bool {
        !self.is_no_value() && !matches!(self, FieldType::Other(_))
    }
}

impl fmt::Display for FieldType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for FieldType {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for FieldType {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Ok(FieldType::from_name(&s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_every_known_name() {
        for ft in FieldType::KNOWN {
            assert_eq!(&FieldType::from_name(ft.as_str()), ft);
        }
        assert_eq!(FieldType::KNOWN.len(), 46);
    }

    #[test]
    fn unknown_name_is_kept() {
        assert_eq!(FieldType::from_name("Fancy"), FieldType::Other("Fancy".into()));
        assert!(!FieldType::from_name("Fancy").stores_value());
    }

    #[test]
    fn classification_matches_frappe() {
        assert!(FieldType::Table.is_no_value() && FieldType::Table.is_table());
        assert!(!FieldType::Table.is_display());
        assert!(FieldType::SectionBreak.is_display());
        assert!(FieldType::Check.is_numeric() && !FieldType::Check.is_float_like());
        assert!(FieldType::Currency.is_float_like());
        assert!(FieldType::Data.stores_value());
    }
}
