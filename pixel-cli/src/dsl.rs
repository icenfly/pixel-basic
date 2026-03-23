use pixel_ops::{
    BatchOptions, FlipAxis, LayerRef, Operation, OperationBatch, PaletteColor, PaletteMode,
    PaletteSpec, Point, Rect, ResizeAnchor, Rgba8,
};

pub fn parse_dsl(input: &str) -> Result<OperationBatch, String> {
    let mut ops = Vec::new();
    let mut selected_layer: Option<LayerRef> = None;

    for (line_number, raw_line) in input.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let tokens = tokenize_line(line)
            .map_err(|message| format!("line {}: {message}", line_number + 1))?;
        if tokens.is_empty() {
            continue;
        }
        let command = tokens[0].as_str();
        match command {
            "select_layer" => {
                let name = tokens.get(1).ok_or_else(|| {
                    format!("line {}: select_layer needs a target", line_number + 1)
                })?;
                if name == "active" {
                    selected_layer = None;
                } else {
                    selected_layer = Some(LayerRef::Name { name: name.clone() });
                }
            }
            "add_layer" => {
                let name = tokens
                    .get(1)
                    .ok_or_else(|| format!("line {}: add_layer needs a name", line_number + 1))?;
                ops.push(Operation::AddLayer {
                    name: name.clone(),
                    visible: true,
                    opacity: 255,
                });
                selected_layer = None;
            }
            "rename_layer" => {
                let name = tokens.get(1).ok_or_else(|| {
                    format!("line {}: rename_layer needs a new name", line_number + 1)
                })?;
                ops.push(Operation::RenameLayer {
                    layer: selected_layer.clone().unwrap_or(LayerRef::Active),
                    name: name.clone(),
                });
            }
            "set_layer_visibility" => {
                let visible = parse_bool(tokens.get(1).map(String::as_str), line_number)?;
                ops.push(Operation::SetLayerVisibility {
                    layer: selected_layer.clone().unwrap_or(LayerRef::Active),
                    visible,
                });
            }
            "set_layer_opacity" => {
                let opacity = parse_u8(tokens.get(1), line_number, "opacity")?;
                ops.push(Operation::SetLayerOpacity {
                    layer: selected_layer.clone().unwrap_or(LayerRef::Active),
                    opacity,
                });
            }
            "set_pixel" => {
                ensure_len(&tokens, 4, line_number, "set_pixel x y color")?;
                ops.push(Operation::SetPixel {
                    layer: selected_layer.clone(),
                    x: parse_u32(tokens.get(1), line_number, "x")?,
                    y: parse_u32(tokens.get(2), line_number, "y")?,
                    color: parse_color(tokens.get(3), line_number)?,
                    quantization: None,
                });
            }
            "draw_line" => {
                ensure_len(&tokens, 6, line_number, "draw_line x0 y0 x1 y1 color")?;
                ops.push(Operation::DrawLine {
                    layer: selected_layer.clone(),
                    from: Point {
                        x: parse_i32(tokens.get(1), line_number, "x0")?,
                        y: parse_i32(tokens.get(2), line_number, "y0")?,
                    },
                    to: Point {
                        x: parse_i32(tokens.get(3), line_number, "x1")?,
                        y: parse_i32(tokens.get(4), line_number, "y1")?,
                    },
                    color: parse_color(tokens.get(5), line_number)?,
                    quantization: None,
                });
            }
            "draw_rect" => {
                ensure_len(&tokens, 6, line_number, "draw_rect x y w h color")?;
                ops.push(Operation::DrawRect {
                    layer: selected_layer.clone(),
                    rect: parse_rect(&tokens, line_number)?,
                    color: parse_color(tokens.get(5), line_number)?,
                    quantization: None,
                });
            }
            "fill_rect" => {
                ensure_len(&tokens, 6, line_number, "fill_rect x y w h color")?;
                ops.push(Operation::FillRect {
                    layer: selected_layer.clone(),
                    rect: parse_rect(&tokens, line_number)?,
                    color: parse_color(tokens.get(5), line_number)?,
                    quantization: None,
                });
            }
            "erase_rect" => {
                ensure_len(&tokens, 5, line_number, "erase_rect x y w h")?;
                ops.push(Operation::EraseRect {
                    layer: selected_layer.clone(),
                    rect: parse_rect(&tokens, line_number)?,
                });
            }
            "flood_fill" => {
                ensure_len(&tokens, 4, line_number, "flood_fill x y color")?;
                ops.push(Operation::FloodFill {
                    layer: selected_layer.clone(),
                    start: Point {
                        x: parse_i32(tokens.get(1), line_number, "x")?,
                        y: parse_i32(tokens.get(2), line_number, "y")?,
                    },
                    color: parse_color(tokens.get(3), line_number)?,
                    quantization: None,
                });
            }
            "replace_color" => {
                ensure_len(&tokens, 3, line_number, "replace_color from to")?;
                ops.push(Operation::ReplaceColor {
                    layer: selected_layer.clone(),
                    from: parse_color(tokens.get(1), line_number)?,
                    to: parse_color(tokens.get(2), line_number)?,
                    quantization: None,
                });
            }
            "clear_layer" => {
                ops.push(Operation::ClearLayer {
                    layer: selected_layer.clone(),
                });
            }
            "resize_canvas" => {
                ensure_len(
                    &tokens,
                    3,
                    line_number,
                    "resize_canvas width height [anchor]",
                )?;
                let anchor = match tokens.get(3).map(String::as_str) {
                    None | Some("top_left") => ResizeAnchor::TopLeft,
                    Some("center") => ResizeAnchor::Center,
                    Some(value) => {
                        return Err(format!(
                            "line {}: unsupported anchor: {value}",
                            line_number + 1
                        ));
                    }
                };
                ops.push(Operation::ResizeCanvas {
                    width: parse_u32(tokens.get(1), line_number, "width")?,
                    height: parse_u32(tokens.get(2), line_number, "height")?,
                    anchor,
                });
            }
            "set_palette" => {
                let mode = tokens
                    .get(1)
                    .ok_or_else(|| format!("line {}: set_palette needs a mode", line_number + 1))?;
                let palette = match mode.as_str() {
                    "unrestricted" => PaletteSpec::default(),
                    "restricted" => {
                        let mut colors = Vec::new();
                        for value in tokens.iter().skip(2) {
                            colors.push(PaletteColor {
                                color: Rgba8::from_hex(value).map_err(|error| {
                                    format!("line {}: {error}", line_number + 1)
                                })?,
                                name: None,
                            });
                        }
                        PaletteSpec {
                            mode: PaletteMode::Restricted,
                            colors,
                        }
                    }
                    _ => {
                        return Err(format!(
                            "line {}: set_palette mode must be unrestricted or restricted",
                            line_number + 1
                        ));
                    }
                };
                ops.push(Operation::SetPalette { palette });
            }
            "move_region" => {
                ensure_len(
                    &tokens,
                    7,
                    line_number,
                    "move_region x y w h dx dy [clear_source]",
                )?;
                let clear_source = match tokens.get(7).map(String::as_str) {
                    None => true,
                    Some(value) => parse_bool(Some(value), line_number)?,
                };
                ops.push(Operation::MoveRegion {
                    layer: selected_layer.clone(),
                    rect: parse_rect(&tokens, line_number)?,
                    dx: parse_i32(tokens.get(5), line_number, "dx")?,
                    dy: parse_i32(tokens.get(6), line_number, "dy")?,
                    clear_source,
                });
            }
            "flip_region" => {
                ensure_len(
                    &tokens,
                    6,
                    line_number,
                    "flip_region x y w h horizontal|vertical",
                )?;
                let axis = match tokens.get(5).map(String::as_str) {
                    Some("horizontal") => FlipAxis::Horizontal,
                    Some("vertical") => FlipAxis::Vertical,
                    Some(other) => {
                        return Err(format!(
                            "line {}: invalid flip axis: {other}",
                            line_number + 1
                        ));
                    }
                    None => unreachable!(),
                };
                ops.push(Operation::FlipRegion {
                    layer: selected_layer.clone(),
                    rect: parse_rect(&tokens, line_number)?,
                    axis,
                });
            }
            _ => {
                return Err(format!(
                    "line {}: unsupported DSL command: {command}",
                    line_number + 1
                ));
            }
        }
    }

    Ok(OperationBatch {
        ops,
        options: BatchOptions::default(),
    })
}

fn parse_rect(tokens: &[String], line_number: usize) -> Result<Rect, String> {
    Ok(Rect {
        x: parse_i32(tokens.get(1), line_number, "x")?,
        y: parse_i32(tokens.get(2), line_number, "y")?,
        width: parse_u32(tokens.get(3), line_number, "width")?,
        height: parse_u32(tokens.get(4), line_number, "height")?,
    })
}

fn ensure_len(
    tokens: &[String],
    expected: usize,
    line_number: usize,
    usage: &str,
) -> Result<(), String> {
    if tokens.len() < expected {
        Err(format!(
            "line {}: expected at least {} tokens, usage: {}",
            line_number + 1,
            expected,
            usage
        ))
    } else {
        Ok(())
    }
}

fn parse_color(value: Option<&String>, line_number: usize) -> Result<Rgba8, String> {
    let value = value.ok_or_else(|| format!("line {}: missing color", line_number + 1))?;
    Rgba8::from_hex(value).map_err(|error| format!("line {}: {error}", line_number + 1))
}

fn parse_u32(value: Option<&String>, line_number: usize, label: &str) -> Result<u32, String> {
    let value = value.ok_or_else(|| format!("line {}: missing {}", line_number + 1, label))?;
    value
        .parse::<u32>()
        .map_err(|_| format!("line {}: invalid {}: {}", line_number + 1, label, value))
}

fn parse_u8(value: Option<&String>, line_number: usize, label: &str) -> Result<u8, String> {
    let value = value.ok_or_else(|| format!("line {}: missing {}", line_number + 1, label))?;
    value
        .parse::<u8>()
        .map_err(|_| format!("line {}: invalid {}: {}", line_number + 1, label, value))
}

fn parse_i32(value: Option<&String>, line_number: usize, label: &str) -> Result<i32, String> {
    let value = value.ok_or_else(|| format!("line {}: missing {}", line_number + 1, label))?;
    value
        .parse::<i32>()
        .map_err(|_| format!("line {}: invalid {}: {}", line_number + 1, label, value))
}

fn parse_bool(value: Option<&str>, line_number: usize) -> Result<bool, String> {
    let value = value.ok_or_else(|| format!("line {}: missing boolean value", line_number + 1))?;
    match value {
        "true" | "on" | "1" => Ok(true),
        "false" | "off" | "0" => Ok(false),
        other => Err(format!(
            "line {}: invalid boolean: {other}",
            line_number + 1
        )),
    }
}

fn tokenize_line(line: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quote = None;

    while let Some(character) = chars.next() {
        match (character, in_quote) {
            ('\\', Some(quote)) => {
                let escaped = chars.next().ok_or_else(|| "dangling escape".to_owned())?;
                if escaped == quote || escaped == '\\' {
                    current.push(escaped);
                } else {
                    current.push('\\');
                    current.push(escaped);
                }
            }
            ('\\', None) => {
                let escaped = chars.next().ok_or_else(|| "dangling escape".to_owned())?;
                current.push(escaped);
            }
            ('"' | '\'', None) => {
                in_quote = Some(character);
            }
            (value, Some(quote)) if value == quote => {
                in_quote = None;
            }
            (value, None) if value.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            (value, _) => current.push(value),
        }
    }

    if in_quote.is_some() {
        return Err("unterminated quote".to_owned());
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::parse_dsl;

    #[test]
    fn parses_simple_program() {
        let batch = parse_dsl(
            r#"
            add_layer hero
            select_layer hero
            fill_rect 0 0 2 2 #FF0000
            draw_line 0 0 1 1 #000000
        "#,
        )
        .expect("dsl should parse");
        assert_eq!(batch.ops.len(), 3);
    }
}
