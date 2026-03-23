use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}

impl Size {
    pub fn pixel_count(self) -> usize {
        self.width as usize * self.height as usize
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn max_x(self) -> i32 {
        self.x + self.width as i32
    }

    pub fn max_y(self) -> i32 {
        self.y + self.height as i32
    }

    pub fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn union(self, other: Rect) -> Rect {
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = self.max_x().max(other.max_x());
        let bottom = self.max_y().max(other.max_y());
        Rect {
            x: left,
            y: top,
            width: (right - left).max(0) as u32,
            height: (bottom - top).max(0) as u32,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba8 {
    pub const TRANSPARENT: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 0,
    };

    pub const BLACK: Self = Self {
        r: 0,
        g: 0,
        b: 0,
        a: 255,
    };

    pub fn from_hex(value: &str) -> Result<Self, String> {
        let trimmed = value.trim();
        let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
        match hex.len() {
            6 => {
                let value = u32::from_str_radix(hex, 16)
                    .map_err(|_| format!("invalid hex color: {trimmed}"))?;
                Ok(Self {
                    r: ((value >> 16) & 0xff) as u8,
                    g: ((value >> 8) & 0xff) as u8,
                    b: (value & 0xff) as u8,
                    a: 255,
                })
            }
            8 => {
                let value = u32::from_str_radix(hex, 16)
                    .map_err(|_| format!("invalid hex color: {trimmed}"))?;
                Ok(Self {
                    r: ((value >> 24) & 0xff) as u8,
                    g: ((value >> 16) & 0xff) as u8,
                    b: ((value >> 8) & 0xff) as u8,
                    a: (value & 0xff) as u8,
                })
            }
            _ => Err(format!(
                "expected 6 or 8 hexadecimal digits for color, got: {trimmed}"
            )),
        }
    }

    pub fn to_hex(self, include_alpha: bool) -> String {
        if include_alpha {
            format!("#{:02X}{:02X}{:02X}{:02X}", self.r, self.g, self.b, self.a)
        } else {
            format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PaletteColor {
    pub color: Rgba8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum PaletteMode {
    #[default]
    Unrestricted,
    Restricted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PaletteSpec {
    #[serde(default)]
    pub mode: PaletteMode,
    #[serde(default)]
    pub colors: Vec<PaletteColor>,
}

impl Default for PaletteSpec {
    fn default() -> Self {
        Self {
            mode: PaletteMode::Unrestricted,
            colors: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum QuantizationMode {
    #[default]
    Reject,
    Quantize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResizeAnchor {
    TopLeft,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlipAxis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayerRef {
    Active,
    Id { id: String },
    Name { name: String },
    Index { index: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub struct BatchOptions {
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default)]
    pub default_quantization: QuantizationMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub struct OperationBatch {
    #[serde(default)]
    pub ops: Vec<Operation>,
    #[serde(default)]
    pub options: BatchOptions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    AddLayer {
        name: String,
        #[serde(default = "default_visible")]
        visible: bool,
        #[serde(default = "default_opacity")]
        opacity: u8,
    },
    RemoveLayer {
        layer: LayerRef,
    },
    RenameLayer {
        layer: LayerRef,
        name: String,
    },
    ReorderLayer {
        layer: LayerRef,
        to_index: usize,
    },
    SetLayerVisibility {
        layer: LayerRef,
        visible: bool,
    },
    SetLayerOpacity {
        layer: LayerRef,
        opacity: u8,
    },
    SetPixel {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        x: u32,
        y: u32,
        color: Rgba8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<QuantizationMode>,
    },
    DrawLine {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        from: Point,
        to: Point,
        color: Rgba8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<QuantizationMode>,
    },
    DrawRect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        rect: Rect,
        color: Rgba8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<QuantizationMode>,
    },
    FillRect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        rect: Rect,
        color: Rgba8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<QuantizationMode>,
    },
    FloodFill {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        start: Point,
        color: Rgba8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<QuantizationMode>,
    },
    ReplaceColor {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        from: Rgba8,
        to: Rgba8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<QuantizationMode>,
    },
    ClearLayer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
    },
    ResizeCanvas {
        width: u32,
        height: u32,
        #[serde(default = "default_resize_anchor")]
        anchor: ResizeAnchor,
    },
    SetPalette {
        palette: PaletteSpec,
    },
    MoveRegion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        rect: Rect,
        dx: i32,
        dy: i32,
        #[serde(default = "default_true")]
        clear_source: bool,
    },
    FlipRegion {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        rect: Rect,
        axis: FlipAxis,
    },
    EraseRect {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        rect: Rect,
    },
    PasteImage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<LayerRef>,
        x: i32,
        y: i32,
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OperationWarning {
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OperationError {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op_index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExecResponse {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_bbox: Option<Rect>,
    #[serde(default)]
    pub warnings: Vec<OperationWarning>,
    #[serde(default)]
    pub artifacts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<OperationError>,
    #[serde(default)]
    pub dry_run: bool,
}

fn default_visible() -> bool {
    true
}

fn default_opacity() -> u8 {
    255
}

fn default_true() -> bool {
    true
}

fn default_resize_anchor() -> ResizeAnchor {
    ResizeAnchor::TopLeft
}
