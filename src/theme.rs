//! Native, portable color themes. Serialized colors are ordinary #RRGGBB strings.
use eframe::egui::{self, Color32, Stroke};
use serde::{Deserialize, Serialize};
use std::{fs, io, path::Path};

fn read_theme_file(path: &Path, limit: u64, size_error: &str) -> Result<Vec<u8>, String> {
    let file = hedit_core::file_io::open_regular(path).map_err(|e| e.to_string())?;
    hedit_core::file_io::read_bounded(file, limit).map_err(|error| {
        if error.kind() == io::ErrorKind::InvalidData {
            size_error.to_owned()
        } else {
            error.to_string()
        }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rgb(pub [u8; 3]);
impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self([r, g, b])
    }
    pub fn color(self) -> Color32 {
        Color32::from_rgb(self.0[0], self.0[1], self.0[2])
    }
    pub fn hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0[0], self.0[1], self.0[2])
    }
    fn luminance(self) -> f32 {
        self.0
            .into_iter()
            .zip([0.2126, 0.7152, 0.0722])
            .map(|(c, weight)| {
                let c = c as f32 / 255.0;
                weight
                    * if c <= 0.04045 {
                        c / 12.92
                    } else {
                        ((c + 0.055) / 1.055).powf(2.4)
                    }
            })
            .sum()
    }
}
impl TryFrom<String> for Rgb {
    type Error = String;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let value = value.strip_prefix('#').unwrap_or(&value);
        if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("Use a six-digit hex color, for example #64D8CB.".into());
        }
        Ok(Self([
            u8::from_str_radix(&value[0..2], 16).map_err(|e| e.to_string())?,
            u8::from_str_radix(&value[2..4], 16).map_err(|e| e.to_string())?,
            u8::from_str_radix(&value[4..6], 16).map_err(|e| e.to_string())?,
        ]))
    }
}
impl From<Rgb> for String {
    fn from(value: Rgb) -> Self {
        value.hex()
    }
}

/// Every color role in a theme, in serialization and catalog order.
macro_rules! roles {
    ($( $field:ident, $variant:ident, $key:literal, $label:literal, $group:ident; )*) => {
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub struct Theme {
            pub version: u32,
            pub name: String,
            pub dark: bool,
            $( pub $field: Rgb, )*
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Role { $( $variant, )* }
        impl Role {
            pub const ALL: [Self; [$($key),*].len()] = [$(Self::$variant),*];
            /// The JSON key for this role.
            pub fn key(self) -> &'static str { match self { $( Self::$variant => $key, )* } }
            pub fn label(self) -> &'static str { match self { $( Self::$variant => $label, )* } }
            pub fn group(self) -> Group { match self { $( Self::$variant => Group::$group, )* } }
        }
        impl Theme {
            pub fn color_mut(&mut self, role: Role) -> &mut Rgb {
                match role { $( Role::$variant => &mut self.$field, )* }
            }
            pub fn color(&self, role: Role) -> Rgb {
                match role { $( Role::$variant => self.$field, )* }
            }
        }
    };
}
roles! {
    background, Background, "background", "Editor background", Interface;
    surface, Surface, "surface", "Surface", Interface;
    panel, Panel, "panel", "Sidebar / toolbar", Interface;
    elevated, Elevated, "elevated", "Controls / hover", Interface;
    border, Border, "border", "Borders", Interface;
    text, Text, "text", "Editor text", Interface;
    muted, Muted, "muted", "Secondary text", Interface;
    accent, Accent, "accent", "Accent / cursor", Interface;
    selection, Selection, "selection", "Selection background", Interface;
    selection_text, SelectionText, "selection_text", "Selection text", Interface;
    warning, Warning, "warning", "Warning", Status;
    error, Error, "error", "Error", Status;
    success, Success, "success", "Success", Status;
    comment, Comment, "comment", "Comments", Syntax;
    keyword, Keyword, "keyword", "Keywords", Syntax;
    string, String, "string", "Strings", Syntax;
    number, Number, "number", "Numbers", Syntax;
    cuda, Cuda, "cuda", "CUDA qualifiers", Syntax;
    function, Function, "function", "Functions", Syntax;
    type_name, Type, "type", "Types", Syntax;
    constant, Constant, "constant", "Constants", Syntax;
    operator, Operator, "operator", "Operators", Syntax;
    property, Property, "property", "Properties / keys", Syntax;
    preprocessor, Preprocessor, "preprocessor", "Preprocessor / attributes", Syntax;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Interface,
    Status,
    Syntax,
}
impl Group {
    pub const ALL: [Self; 3] = [Self::Interface, Self::Syntax, Self::Status];
    pub fn label(self) -> &'static str {
        match self {
            Self::Interface => "Interface",
            Self::Status => "Status",
            Self::Syntax => "Syntax",
        }
    }
}

/// Roles added in theme version 2. Older files inherit them from a version-1 role.
const DERIVED: [(Role, Role); 6] = [
    (Role::Function, Role::Text),
    (Role::Type, Role::Text),
    (Role::Constant, Role::Number),
    (Role::Operator, Role::Text),
    (Role::Property, Role::Keyword),
    (Role::Preprocessor, Role::Keyword),
];

impl Default for Theme {
    fn default() -> Self {
        builtin(INK).expect("Hedit Ink is built in")
    }
}

impl Serialize for Theme {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(Role::ALL.len() + 3))?;
        map.serialize_entry("version", &self.version)?;
        map.serialize_entry("name", &self.name)?;
        map.serialize_entry("dark", &self.dark)?;
        for role in Role::ALL {
            map.serialize_entry(role.key(), &self.color(role))?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Theme {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let fields = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        let text = |key: &str| -> Result<Option<String>, D::Error> {
            fields
                .get(key)
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| D::Error::custom(format!("`{key}` must be a string")))
                })
                .transpose()
        };
        let base = match text("base")? {
            Some(name) => builtin(&name)
                .ok_or_else(|| D::Error::custom(format!("unknown base theme `{name}`")))?,
            None => Theme::default(),
        };
        let mut theme = Theme {
            name: base.name.clone(),
            ..base
        };
        for (key, value) in &fields {
            match key.as_str() {
                "version" => {
                    theme.version = value
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok())
                        .ok_or_else(|| D::Error::custom("`version` must be a number"))?
                }
                "name" => theme.name = text("name")?.unwrap_or_default(),
                "dark" => {
                    theme.dark = value
                        .as_bool()
                        .ok_or_else(|| D::Error::custom("`dark` must be true or false"))?
                }
                "base" => {}
                key => {
                    let role = Role::ALL
                        .into_iter()
                        .find(|role| role.key() == key)
                        .ok_or_else(|| D::Error::custom(format!("unknown field `{key}`")))?;
                    let color = text(key)?.expect("field is present");
                    *theme.color_mut(role) = Rgb::try_from(color)
                        .map_err(|e| D::Error::custom(format!("`{key}`: {e}")))?;
                }
            }
        }
        if !(1..=VERSION).contains(&theme.version) {
            return Err(D::Error::custom(format!(
                "unsupported theme version {}; expected 1 or {VERSION}",
                theme.version
            )));
        }
        for (role, source) in DERIVED {
            if !fields.contains_key(role.key()) && fields.contains_key(source.key()) {
                *theme.color_mut(role) = theme.color(source);
            }
        }
        // Files may use an older format; in memory every theme is current.
        theme.version = VERSION;
        Ok(theme)
    }
}

pub const INK: &str = "Hedit Ink";
pub const PAPER: &str = "Hedit Paper";

/// A built-in palette. Colors follow `Role::ALL`.
struct Builtin {
    name: &'static str,
    dark: bool,
    colors: [&'static str; Role::ALL.len()],
}

#[rustfmt::skip]
const BUILTINS: &[Builtin] = &[
    // background surface panel elevated border text muted accent selection selection_text
    // warning error success | comment keyword string number cuda function type constant operator property preprocessor
    Builtin { name: INK, dark: true, colors: [
        "#201E1B", "#302C27", "#171512", "#302C27", "#474139", "#F0E9DD", "#C5BBAF", "#F4B45D", "#6A4422", "#FFF5E2",
        "#F2C267", "#FFAA9D", "#91CF9E",
        "#ABA092", "#E3A5CA", "#B5CF89", "#F4A171", "#76CDC9", "#8FC5E6", "#E8C783", "#F6B598", "#D0AFE7", "#A6D4C0", "#DFA7A1"] },
    Builtin { name: "One Dark", dark: true, colors: [
        "#282C34", "#2C313A", "#21252B", "#333842", "#3E4451", "#ABB2BF", "#8B929E", "#528BFF", "#3E4451", "#E6E9EF",
        "#E5C07B", "#E06C75", "#98C379",
        "#7F848E", "#C678DD", "#98C379", "#D19A66", "#56B6C2", "#61AFEF", "#E5C07B", "#D19A66", "#56B6C2", "#E06C75", "#C678DD"] },
    Builtin { name: "Dracula", dark: true, colors: [
        "#282A36", "#2E303E", "#21222C", "#3A3C4E", "#44475A", "#F8F8F2", "#A4ACCF", "#BD93F9", "#44475A", "#F8F8F2",
        "#FFB86C", "#FF5555", "#50FA7B",
        "#6272A4", "#FF79C6", "#F1FA8C", "#BD93F9", "#8BE9FD", "#50FA7B", "#8BE9FD", "#BD93F9", "#FF79C6", "#66D9EF", "#FF79C6"] },
    Builtin { name: "Monokai", dark: true, colors: [
        "#272822", "#2D2E27", "#1E1F1C", "#3E3D32", "#49483E", "#F8F8F2", "#A59F85", "#A6E22E", "#49483E", "#F8F8F2",
        "#E6DB74", "#F92672", "#A6E22E",
        "#88846F", "#F92672", "#E6DB74", "#AE81FF", "#66D9EF", "#A6E22E", "#66D9EF", "#AE81FF", "#F92672", "#FD971F", "#F92672"] },
    Builtin { name: "Nord", dark: true, colors: [
        "#2E3440", "#353C4A", "#2B303B", "#3B4252", "#434C5E", "#D8DEE9", "#A3B1C6", "#88C0D0", "#434C5E", "#ECEFF4",
        "#EBCB8B", "#BF616A", "#A3BE8C",
        "#7B88A1", "#81A1C1", "#A3BE8C", "#B48EAD", "#8FBCBB", "#88C0D0", "#8FBCBB", "#81A1C1", "#81A1C1", "#8FBCBB", "#5E81AC"] },
    Builtin { name: "Gruvbox Dark", dark: true, colors: [
        "#282828", "#32302F", "#1D2021", "#3C3836", "#504945", "#EBDBB2", "#A89984", "#FE8019", "#504945", "#FBF1C7",
        "#FABD2F", "#FB4934", "#B8BB26",
        "#928374", "#FB4934", "#B8BB26", "#D3869B", "#8EC07C", "#B8BB26", "#FABD2F", "#D3869B", "#8EC07C", "#83A598", "#8EC07C"] },
    Builtin { name: "Solarized Dark", dark: true, colors: [
        "#002B36", "#073642", "#00252F", "#0A4250", "#194E5B", "#93A1A1", "#839496", "#268BD2", "#0A4F5E", "#EEE8D5",
        "#B58900", "#DC322F", "#859900",
        "#657B83", "#859900", "#2AA198", "#D33682", "#6C71C4", "#268BD2", "#B58900", "#CB4B16", "#859900", "#268BD2", "#CB4B16"] },
    Builtin { name: "Tokyo Night", dark: true, colors: [
        "#1A1B26", "#1F2335", "#16161E", "#292E42", "#3B4261", "#C0CAF5", "#9AA5CE", "#7AA2F7", "#33467C", "#E3E9FF",
        "#E0AF68", "#F7768E", "#9ECE6A",
        "#565F89", "#BB9AF7", "#9ECE6A", "#FF9E64", "#7DCFFF", "#7AA2F7", "#2AC3DE", "#FF9E64", "#89DDFF", "#73DACA", "#7DCFFF"] },
    Builtin { name: "Catppuccin Mocha", dark: true, colors: [
        "#1E1E2E", "#24273A", "#181825", "#313244", "#45475A", "#CDD6F4", "#A6ADC8", "#CBA6F7", "#45475A", "#E6EBFF",
        "#F9E2AF", "#F38BA8", "#A6E3A1",
        "#9399B2", "#CBA6F7", "#A6E3A1", "#FAB387", "#94E2D5", "#89B4FA", "#F9E2AF", "#FAB387", "#89DCEB", "#B4BEFE", "#F5C2E7"] },
    Builtin { name: "GitHub Dark", dark: true, colors: [
        "#0D1117", "#161B22", "#010409", "#21262D", "#30363D", "#E6EDF3", "#9198A1", "#4493F8", "#264F78", "#F0F6FC",
        "#D29922", "#F85149", "#3FB950",
        "#8B949E", "#FF7B72", "#A5D6FF", "#79C0FF", "#FFA657", "#D2A8FF", "#FFA657", "#79C0FF", "#FF7B72", "#79C0FF", "#FF7B72"] },
    Builtin { name: "Rosé Pine", dark: true, colors: [
        "#191724", "#1F1D2E", "#1F1D2E", "#26233A", "#403D52", "#E0DEF4", "#908CAA", "#EBBCBA", "#403D52", "#F4F2FF",
        "#F6C177", "#EB6F92", "#9CCFD8",
        "#6E6A86", "#31748F", "#F6C177", "#EBBCBA", "#9CCFD8", "#EBBCBA", "#9CCFD8", "#EBBCBA", "#908CAA", "#C4A7E7", "#EB6F92"] },
    Builtin { name: PAPER, dark: false, colors: [
        "#FFFCF6", "#FFFEF9", "#F5EFE4", "#EBE5DA", "#D9D2C6", "#302C26", "#655B50", "#944600", "#FFCE8C", "#462809",
        "#805101", "#A53330", "#216944",
        "#72685C", "#92457E", "#536D2B", "#AB4821", "#176D73", "#286391", "#875715", "#A0424E", "#74508F", "#326656", "#9D475C"] },
    Builtin { name: "One Light", dark: false, colors: [
        "#FAFAFA", "#F0F0F1", "#EAEAEB", "#E5E5E6", "#DBDBDC", "#383A42", "#696C77", "#526FFF", "#E5E5E6", "#232324",
        "#C18401", "#E45649", "#50A14F",
        "#A0A1A7", "#A626A4", "#50A14F", "#986801", "#0184BC", "#4078F2", "#C18401", "#986801", "#0184BC", "#E45649", "#A626A4"] },
    Builtin { name: "GitHub Light", dark: false, colors: [
        "#FFFFFF", "#F6F8FA", "#F6F8FA", "#EAEEF2", "#D0D7DE", "#1F2328", "#59636E", "#0969DA", "#B6E3FF", "#1F2328",
        "#9A6700", "#D1242F", "#1A7F37",
        "#6E7781", "#CF222E", "#0A3069", "#0550AE", "#953800", "#8250DF", "#953800", "#0550AE", "#CF222E", "#0550AE", "#CF222E"] },
    Builtin { name: "Solarized Light", dark: false, colors: [
        "#FDF6E3", "#F5EFDC", "#EEE8D5", "#E6DFC8", "#D8D0B8", "#586E75", "#657B83", "#268BD2", "#E2DBC4", "#073642",
        "#B58900", "#DC322F", "#859900",
        "#93A1A1", "#859900", "#2AA198", "#D33682", "#6C71C4", "#268BD2", "#B58900", "#CB4B16", "#859900", "#268BD2", "#CB4B16"] },
    Builtin { name: "Gruvbox Light", dark: false, colors: [
        "#FBF1C7", "#F9F5D7", "#F2E5BC", "#EBDBB2", "#D5C4A1", "#3C3836", "#7C6F64", "#AF3A03", "#D5C4A1", "#282828",
        "#B57614", "#9D0006", "#79740E",
        "#928374", "#9D0006", "#79740E", "#8F3F71", "#427B58", "#79740E", "#B57614", "#8F3F71", "#427B58", "#076678", "#427B58"] },
    Builtin { name: "Catppuccin Latte", dark: false, colors: [
        "#EFF1F5", "#E9ECF2", "#E6E9EF", "#DCE0E8", "#CCD0DA", "#4C4F69", "#6C6F85", "#8839EF", "#CCD0DA", "#363A4F",
        "#DF8E1D", "#D20F39", "#40A02B",
        "#7C7F93", "#8839EF", "#40A02B", "#FE640B", "#179299", "#1E66F5", "#DF8E1D", "#FE640B", "#04A5E5", "#7287FD", "#EA76CB"] },
    Builtin { name: "Rosé Pine Dawn", dark: false, colors: [
        "#FAF4ED", "#FFFAF3", "#FFFAF3", "#F2E9E1", "#DFDAD9", "#575279", "#797593", "#D7827E", "#DFDAD9", "#464261",
        "#EA9D34", "#B4637A", "#56949F",
        "#9893A5", "#286983", "#EA9D34", "#D7827E", "#56949F", "#D7827E", "#56949F", "#D7827E", "#797593", "#907AA9", "#B4637A"] },
    Builtin { name: "Ayu Dark", dark: true, colors: [
        "#10141C", "#141821", "#0D1017", "#1B1F29", "#1B1F29", "#BFBDB6", "#828E9F", "#E6B450", "#193B5C", "#FFFFFF",
        "#E6B450", "#D95757", "#AAD94C",
        "#626A73", "#FF8F40", "#AAD94C", "#D2A6FF", "#95E6CB", "#FFB454", "#59C2FF", "#D2A6FF", "#F29668", "#59C2FF", "#E6C08A"] },
    Builtin { name: "Night Owl", dark: true, colors: [
        "#011627", "#0B253A", "#011627", "#122D42", "#1D3B53", "#D6DEEB", "#5F7E97", "#82AAFF", "#1D3B53", "#D6DEEB",
        "#ECC48D", "#EF5350", "#ADDB67",
        "#637777", "#C792EA", "#ECC48D", "#F78C6C", "#7FDBCA", "#82AAFF", "#FFEB95", "#F78C6C", "#7FDBCA", "#BAEBE2", "#C792EA"] },
    Builtin { name: "Cobalt2", dark: true, colors: [
        "#193549", "#1F4662", "#15232D", "#234E6D", "#0D3A58", "#FFFFFF", "#AAAAAA", "#FFC600", "#0050A4", "#FFFFFF",
        "#FFC600", "#FF5630", "#3AD900",
        "#0088FF", "#FF9D00", "#A5FF90", "#FF628C", "#80FFBB", "#FFC600", "#FF68B8", "#FF628C", "#FF9D00", "#9EFFFF", "#FF9D00"] },
    Builtin { name: "Everforest Dark", dark: true, colors: [
        "#2D353B", "#343F44", "#232A2E", "#3D484D", "#475258", "#D3C6AA", "#9DA9A0", "#A7C080", "#543A48", "#D3C6AA",
        "#DBBC7F", "#E67E80", "#A7C080",
        "#859289", "#E67E80", "#A7C080", "#D699B6", "#83C092", "#A7C080", "#DBBC7F", "#D699B6", "#E69875", "#7FBBB3", "#83C092"] },
    Builtin { name: "Kanagawa Wave", dark: true, colors: [
        "#1F1F28", "#2A2A37", "#16161D", "#363646", "#54546D", "#DCD7BA", "#938AA9", "#7E9CD8", "#2D4F67", "#DCD7BA",
        "#DCA561", "#E82424", "#76946A",
        "#727169", "#957FB8", "#98BB6C", "#D27E99", "#7AA89F", "#7E9CD8", "#7FB4CA", "#FFA066", "#C0A36E", "#DCD7BA", "#E46876"] },
    Builtin { name: "Ayu Light", dark: false, colors: [
        "#FCFCFC", "#FFFFFF", "#F8F9FA", "#EBEEF0", "#DDE1E5", "#5C6166", "#6B7D8F", "#B87910", "#D7E4F6", "#5C6166",
        "#B87910", "#E65050", "#6CBF43",
        "#ADAEB1", "#FA8532", "#86B300", "#A37ACC", "#4CBF99", "#EBA400", "#22A4E6", "#A37ACC", "#E59645", "#55B4D4", "#E59645"] },
    Builtin { name: "Light Owl", dark: false, colors: [
        "#FBFBFB", "#FFFFFF", "#F0F0F0", "#E0E0E0", "#D9D9D9", "#403F53", "#5F7E97", "#994CC3", "#E0E0E0", "#403F53",
        "#B28500", "#E64D49", "#2AA298",
        "#989FB1", "#994CC3", "#4876D6", "#AA0982", "#0C969B", "#4876D6", "#0C969B", "#AA0982", "#0C969B", "#0C969B", "#994CC3"] },
    Builtin { name: "Quiet Light", dark: false, colors: [
        "#F5F5F5", "#FFFFFF", "#F2F2F2", "#E8E8E8", "#D3D3D3", "#333333", "#705697", "#705697", "#C9D0D9", "#333333",
        "#9C5D27", "#AA3731", "#448C27",
        "#AAAAAA", "#4B69C6", "#448C27", "#9C5D27", "#7A3E9D", "#AA3731", "#7A3E9D", "#9C5D27", "#777777", "#7A3E9D", "#4B69C6"] },
    Builtin { name: "Everforest Light", dark: false, colors: [
        "#FDF6E3", "#F4F0D9", "#EFEBD4", "#E6E2CC", "#E0DCC7", "#5C6A72", "#74816E", "#8DA101", "#EAEDC8", "#5C6A72",
        "#DFA000", "#F85552", "#8DA101",
        "#939F91", "#F85552", "#8DA101", "#DF69BA", "#35A77C", "#8DA101", "#DFA000", "#DF69BA", "#F57D26", "#3A94C5", "#35A77C"] },
    Builtin { name: "Flexoki Light", dark: false, colors: [
        "#FFFCF0", "#F2F0E5", "#F2F0E5", "#E6E4D9", "#DAD8CE", "#100F0F", "#6F6E69", "#205EA6", "#CECDC3", "#100F0F",
        "#AD8301", "#AF3029", "#66800B",
        "#878580", "#66800B", "#24837B", "#A02F6F", "#BC5215", "#205EA6", "#AD8301", "#5E409D", "#6F6E69", "#205EA6", "#BC5215"] },
    Builtin { name: "Tomorrow Night", dark: true, colors: [
        "#1D1F21", "#282A2E", "#17191B", "#373B41", "#4D5057", "#C5C8C6", "#969896", "#81A2BE", "#373B41", "#C5C8C6",
        "#F0C674", "#CC6666", "#B5BD68",
        "#969896", "#B294BB", "#B5BD68", "#DE935F", "#8ABEB7", "#81A2BE", "#F0C674", "#DE935F", "#8ABEB7", "#CC6666", "#B294BB"] },
    Builtin { name: "Horizon", dark: true, colors: [
        "#1C1E26", "#232530", "#1A1C23", "#2E303E", "#3D4054", "#D5D8DA", "#6C6F93", "#E95378", "#2E303E", "#D5D8DA",
        "#FAB795", "#F43E5C", "#09F7A0",
        "#6C6F93", "#B877DB", "#FAB795", "#F09483", "#25B0BC", "#25B0BC", "#FAC29A", "#F09483", "#BBBBBB", "#E95678", "#B877DB"] },
    Builtin { name: "Iceberg Dark", dark: true, colors: [
        "#161821", "#1E2132", "#12131B", "#2A3158", "#3E445E", "#C6C8D1", "#818596", "#84A0C6", "#272C42", "#C6C8D1",
        "#E2A478", "#E27878", "#B4BE82",
        "#6B7089", "#84A0C6", "#89B8C2", "#A093C7", "#B4BE82", "#84A0C6", "#84A0C6", "#A093C7", "#84A0C6", "#89B8C2", "#B4BE82"] },
    Builtin { name: "PaperColor Dark", dark: true, colors: [
        "#1C1C1C", "#303030", "#262626", "#3A3A3A", "#585858", "#D0D0D0", "#808080", "#FFAF00", "#8787AF", "#000000",
        "#D7AF5F", "#FF5FAF", "#5FAF00",
        "#808080", "#AF87D7", "#D7AF5F", "#FF5FAF", "#D7875F", "#5FAFD7", "#AFD700", "#FF5FAF", "#D7875F", "#5FAFD7", "#5FAF5F"] },
    Builtin { name: "SynthWave '84", dark: true, colors: [
        "#262335", "#2A2139", "#241B2F", "#34294F", "#495495", "#FFFFFF", "#9D8BCA", "#F97E72", "#413E4E", "#FFFFFF",
        "#FEDE5D", "#FE4450", "#72F1B8",
        "#848BBD", "#FEDE5D", "#FF8B39", "#F97E72", "#36F9F6", "#36F9F6", "#FE4450", "#F97E72", "#67CDCC", "#FF7EDB", "#72F1B8"] },
    Builtin { name: "Tomorrow", dark: false, colors: [
        "#FFFFFF", "#EFEFEF", "#EFEFEF", "#E0E0E0", "#D6D6D6", "#4D4D4C", "#70716D", "#4271AE", "#D6D6D6", "#4D4D4C",
        "#EAB700", "#C82829", "#718C00",
        "#8E908C", "#8959A8", "#718C00", "#F5871F", "#3E999F", "#4271AE", "#EAB700", "#F5871F", "#3E999F", "#C82829", "#8959A8"] },
    Builtin { name: "Horizon Bright", dark: false, colors: [
        "#FDF0ED", "#FADAD1", "#FDF0ED", "#F9CBBE", "#EDC5BB", "#06060C", "#84645F", "#E84A72", "#F9CBBE", "#06060C",
        "#F77D26", "#F43E5C", "#1EB980",
        "#977F7A", "#8A31B9", "#F6661E", "#DC3318", "#1D8991", "#1D8991", "#F77D26", "#DC3318", "#333333", "#DA103F", "#8A31B9"] },
    Builtin { name: "Iceberg Light", dark: false, colors: [
        "#E8E9EC", "#F3F4F7", "#DCDFE7", "#CAD0DE", "#A7B2CD", "#33374C", "#667194", "#2D539E", "#C9CDD7", "#33374C",
        "#C57339", "#CC517A", "#668E3D",
        "#8389A3", "#2D539E", "#3F83A6", "#7759B4", "#668E3D", "#2D539E", "#2D539E", "#7759B4", "#2D539E", "#3F83A6", "#668E3D"] },
    Builtin { name: "PaperColor Light", dark: false, colors: [
        "#EEEEEE", "#E4E4E4", "#E4E4E4", "#D0D0D0", "#BCBCBC", "#444444", "#6C6C6C", "#005F87", "#D0D0D0", "#444444",
        "#D75F00", "#AF0000", "#008700",
        "#878787", "#8700AF", "#5F8700", "#D75F00", "#005F87", "#0087AF", "#D70087", "#D75F00", "#005F87", "#0087AF", "#D70000"] },
    Builtin { name: "Alabaster", dark: false, colors: [
        "#F7F7F7", "#F0F0F0", "#F0F0F0", "#E6E6E6", "#DDDDDD", "#000000", "#777777", "#007ACC", "#BFDBFE", "#000000",
        "#CB9000", "#AA3731", "#448C27",
        "#AA3731", "#000000", "#448C27", "#7A3E9D", "#000000", "#325CC0", "#325CC0", "#7A3E9D", "#777777", "#000000", "#000000"] },

];

/// The built-in themes, dark themes first, each group in catalog order.
pub fn builtins() -> &'static [Theme] {
    static THEMES: std::sync::OnceLock<Vec<Theme>> = std::sync::OnceLock::new();
    THEMES.get_or_init(|| {
        let mut themes: Vec<_> = BUILTINS
            .iter()
            .map(|builtin| {
                let mut theme = Theme {
                    version: VERSION,
                    name: builtin.name.into(),
                    dark: builtin.dark,
                    ..ZERO
                };
                for (role, color) in Role::ALL.into_iter().zip(builtin.colors) {
                    *theme.color_mut(role) =
                        Rgb::try_from(color.to_owned()).expect("built-in colors are valid");
                }
                theme
            })
            .collect();
        themes.sort_by_key(|theme| !theme.dark);
        themes
    })
}

/// A built-in theme by name, ignoring case.
pub fn builtin(name: &str) -> Option<Theme> {
    builtins()
        .iter()
        .find(|theme| theme.name.eq_ignore_ascii_case(name))
        .cloned()
}

pub const VERSION: u32 = 2;
const MAX_NAME_CHARS: usize = 80;
const BLACK: Rgb = Rgb::new(0, 0, 0);
const ZERO: Theme = Theme {
    version: VERSION,
    name: String::new(),
    dark: true,
    background: BLACK,
    surface: BLACK,
    panel: BLACK,
    elevated: BLACK,
    border: BLACK,
    text: BLACK,
    muted: BLACK,
    accent: BLACK,
    selection: BLACK,
    selection_text: BLACK,
    warning: BLACK,
    error: BLACK,
    success: BLACK,
    comment: BLACK,
    keyword: BLACK,
    string: BLACK,
    number: BLACK,
    cuda: BLACK,
    function: BLACK,
    type_name: BLACK,
    constant: BLACK,
    operator: BLACK,
    property: BLACK,
    preprocessor: BLACK,
};

impl Theme {
    pub fn paper() -> Self {
        builtin(PAPER).expect("Hedit Paper is built in")
    }
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=VERSION).contains(&self.version) {
            return Err(format!(
                "Unsupported theme version {}. Expected 1 or {VERSION}.",
                self.version
            ));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > MAX_NAME_CHARS {
            return Err("Theme name must contain 1–80 characters.".into());
        }
        Ok(())
    }
    pub fn from_json(json: &str) -> Result<Self, String> {
        let theme: Self = serde_json::from_str(json).map_err(|e| format!("Invalid theme: {e}"))?;
        theme.validate()?;
        Ok(theme)
    }
    pub fn to_json(&self) -> Result<String, String> {
        self.validate()?;
        let theme = Theme {
            version: VERSION,
            ..self.clone()
        };
        serde_json::to_string_pretty(&theme).map_err(|e| e.to_string())
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = read_theme_file(path, 64 * 1024, "Theme files must be at most 64 KiB.")?;
        let json = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
        Self::from_json(json)
    }
    pub fn load_import(path: &Path) -> Result<Self, String> {
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("tmtheme"))
        {
            let bytes = read_theme_file(path, 1024 * 1024, "Color schemes must be at most 1 MiB.")?;
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            crate::syntax::grammar::import_tm_theme(&bytes, &stem)
        } else {
            Self::load(path)
        }
    }
    pub fn export(&self, path: &Path) -> Result<(), String> {
        crate::projects::write_durable(path, self.to_json()?.as_bytes())
    }
    /// Keep the large sidebar surface close to the editor with a slight theme tint.
    pub fn sidebar_background(&self) -> Rgb {
        let [r, g, b, _] = self
            .background
            .color()
            .lerp_to_gamma(self.elevated.color(), 0.2)
            .to_array();
        Rgb::new(r, g, b)
    }
    /// Neutral control and menu hover surface, shared across the workbench.
    pub fn hover(&self) -> Rgb {
        let sidebar = self.sidebar_background();
        for step in 0..=20 {
            let t = step as f32 / 20.0;
            let hover = Rgb(std::array::from_fn(|i| {
                (self.elevated.0[i] as f32 * (1.0 - t) + self.text.0[i] as f32 * t).round() as u8
            }));
            if Self::contrast(hover, self.surface) >= 1.2
                && Self::contrast(hover, self.panel) >= 1.2
                && Self::contrast(hover, self.elevated) >= 1.2
                && Self::contrast(hover, sidebar) >= 1.2
                && Self::contrast(self.text, hover) >= 3.0
            {
                return hover;
            }
        }
        self.elevated
    }
    /// A readable foreground for primary actions, including user-defined accents.
    pub fn accent_text(&self) -> Rgb {
        let black = Rgb::new(0, 0, 0);
        let white = Rgb::new(255, 255, 255);
        if Self::contrast(white, self.accent) >= Self::contrast(black, self.accent) {
            white
        } else {
            black
        }
    }
    pub fn contrast(a: Rgb, b: Rgb) -> f32 {
        let (a, b) = (a.luminance(), b.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    pub fn apply(&self, ctx: &egui::Context) {
        let mut style = (*ctx.global_style()).clone();
        let mut v = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        v.override_text_color = Some(self.text.color());
        v.panel_fill = self.panel.color();
        v.window_fill = self.surface.color();
        v.extreme_bg_color = self.background.color();
        v.faint_bg_color = self.surface.color();
        v.code.bg_color = self.background.color();
        v.hyperlink_color = self.accent.color();
        v.warn_fg_color = self.warning.color();
        v.error_fg_color = self.error.color();
        v.selection.bg_fill = self.selection.color();
        v.selection.stroke = Stroke::new(1.0_f32, self.selection_text.color());
        v.window_stroke = Stroke::new(1.0_f32, self.border.color());
        v.window_corner_radius = egui::CornerRadius::same(14);
        v.menu_corner_radius = egui::CornerRadius::same(10);
        v.window_shadow = egui::epaint::Shadow {
            offset: [0, 5],
            blur: 16,
            spread: 0,
            color: Color32::from_black_alpha(if self.dark { 70 } else { 35 }),
        };
        v.popup_shadow = egui::epaint::Shadow {
            offset: [0, 3],
            blur: 10,
            spread: 0,
            color: Color32::from_black_alpha(if self.dark { 60 } else { 30 }),
        };
        v.widgets.noninteractive.bg_fill = self.surface.color();
        v.widgets.noninteractive.weak_bg_fill = self.surface.color();
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, self.border.color());
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, self.muted.color());
        for w in [
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.bg_fill = self.elevated.color();
            w.weak_bg_fill = self.surface.color();
            w.bg_stroke = Stroke::new(1.0_f32, self.border.color());
            w.fg_stroke = Stroke::new(1.0_f32, self.text.color());
            w.corner_radius = egui::CornerRadius::same(8);
            w.expansion = 0.0;
        }
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, self.border.color());
        v.widgets.active.bg_stroke = Stroke::new(1.0_f32, self.accent.color());
        // Menus drop button strokes, so hover and open states need a visible fill.
        v.widgets.hovered.weak_bg_fill = self.hover().color();
        v.widgets.open.weak_bg_fill = self.hover().color();
        v.widgets.active.bg_fill = self.selection.color();
        v.widgets.active.weak_bg_fill = self.selection.color();
        v.widgets.active.fg_stroke = Stroke::new(1.0_f32, self.selection_text.color());
        v.text_cursor.stroke = Stroke::new(1.5_f32, self.accent.color());
        style.visuals = v;
        style
            .text_styles
            .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
        style
            .text_styles
            .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
        style.spacing.item_spacing = egui::vec2(6.0, 3.0);
        style.spacing.button_padding = egui::vec2(8.0, 3.0);
        style.spacing.interact_size.y = 22.0;
        style.spacing.scroll.bar_width = 7.0;
        // Pin egui's own light/dark choice so a system appearance change cannot
        // swap in its default style for the other mode.
        ctx.set_theme(if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        });
        ctx.set_global_style(style);
    }
}

/// A theme saved in the user's theme folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserTheme {
    pub path: std::path::PathBuf,
    pub theme: Theme,
}

/// At most this many files are read from a theme folder.
pub const LIBRARY_LIMIT: usize = 200;

/// Read `*.json` themes from `dir`, sorted by name. Unreadable files are reported, not fatal.
pub fn load_library(dir: &Path) -> (Vec<UserTheme>, Vec<String>) {
    let mut themes = Vec::new();
    let mut errors = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (themes, errors),
        Err(error) => return (themes, vec![format!("{}: {error}", dir.display())]),
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json") && path.is_file())
        .collect();
    paths.sort();
    if paths.len() > LIBRARY_LIMIT {
        errors.push(format!(
            "Only the first {LIBRARY_LIMIT} themes in {} were loaded.",
            dir.display()
        ));
        paths.truncate(LIBRARY_LIMIT);
    }
    for path in paths {
        match Theme::load(&path) {
            Ok(theme) => themes.push(UserTheme { path, theme }),
            Err(error) => errors.push(format!(
                "{}: {error}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    themes.sort_by_key(|t| t.theme.name.to_lowercase());
    (themes, errors)
}

/// `name`, or `name 2`, `name 3`, … so it differs from every name in `taken`, ignoring case.
pub fn unique_name<'a>(name: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
    let name = name.trim();
    let prefix = |limit| {
        let end = name
            .char_indices()
            .nth(limit)
            .map_or(name.len(), |(byte, _)| byte);
        name[..end].trim_end()
    };
    let free = |candidate: &str| {
        let candidate = candidate.to_lowercase();
        !taken
            .clone()
            .any(|other| other.trim().to_lowercase() == candidate)
    };
    if free(prefix(MAX_NAME_CHARS)) {
        return prefix(MAX_NAME_CHARS).to_owned();
    }
    (2..)
        .map(|n| {
            let suffix = format!(" {n}");
            format!("{}{suffix}", prefix(MAX_NAME_CHARS - suffix.len()))
        })
        .find(|candidate| free(candidate))
        .expect("a free name exists")
}

/// Write `theme` into `dir`, replacing `existing` or choosing a new file name.
pub fn save_to_library(
    dir: &Path,
    theme: &Theme,
    existing: Option<&Path>,
) -> Result<std::path::PathBuf, String> {
    if builtin(theme.name.trim()).is_some() {
        return Err(format!(
            "“{}” is a built-in theme. Choose another name.",
            theme.name.trim()
        ));
    }
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = match existing {
        Some(path) => path.to_owned(),
        None => {
            let slug = slug(&theme.name);
            // Leave room for the extension and the collision suffix on
            // filesystems with a 255-byte component limit.
            let slug = slug[..slug.floor_char_boundary(224)].trim_end_matches('-');
            (1..)
                .map(|n| {
                    dir.join(if n == 1 {
                        format!("{slug}.json")
                    } else {
                        format!("{slug}-{n}.json")
                    })
                })
                .find(|path| !path.exists())
                .expect("a free file name exists")
        }
    };
    theme.export(&path)?;
    Ok(path)
}

/// A lowercase, hyphenated file stem for a theme name.
pub fn slug(name: &str) -> String {
    let slug = name
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "theme".into()
    } else {
        slug
    }
}
