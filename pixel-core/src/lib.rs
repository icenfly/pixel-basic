use image::ImageReader;
use pixel_ops::{
    BatchOptions, FlipAxis, LayerRef, Operation, OperationBatch, OperationWarning, PaletteMode,
    PaletteSpec, Point, QuantizationMode, Rect, ResizeAnchor, Rgba8, Size,
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt::{Display, Formatter};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    pub id: String,
    pub name: String,
    pub visible: bool,
    pub opacity: u8,
    pub pixels: Vec<Rgba8>,
}

impl Layer {
    pub fn blank(id: String, name: String, size: Size) -> Self {
        Self {
            id,
            name,
            visible: true,
            opacity: 255,
            pixels: vec![Rgba8::TRANSPARENT; size.pixel_count()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub size: Size,
    pub background: Rgba8,
    pub layers: Vec<Layer>,
    pub active_layer_id: Option<String>,
    pub palette: PaletteSpec,
    pub next_layer_index: u64,
}

impl Document {
    pub fn new(size: Size) -> Self {
        let base = Layer::blank("layer-1".to_owned(), "base".to_owned(), size);
        Self {
            size,
            background: Rgba8::TRANSPARENT,
            layers: vec![base],
            active_layer_id: Some("layer-1".to_owned()),
            palette: PaletteSpec::default(),
            next_layer_index: 2,
        }
    }

    pub fn composite_pixels(&self) -> Vec<Rgba8> {
        let mut output = vec![self.background; self.size.pixel_count()];
        for layer in self.layers.iter().filter(|layer| layer.visible) {
            for (dst, src) in output.iter_mut().zip(layer.pixels.iter()) {
                *dst = blend_rgba(*dst, apply_layer_opacity(*src, layer.opacity));
            }
        }
        output
    }

    fn generate_layer_id(&mut self) -> String {
        let id = format!("layer-{}", self.next_layer_index);
        self.next_layer_index += 1;
        id
    }

    fn active_layer_index(&self) -> Option<usize> {
        self.active_layer_id
            .as_ref()
            .and_then(|id| self.layers.iter().position(|layer| &layer.id == id))
    }

    fn resolve_layer_index(&self, layer_ref: Option<&LayerRef>) -> Result<usize, CoreError> {
        match layer_ref {
            None | Some(LayerRef::Active) => self
                .active_layer_index()
                .or_else(|| (!self.layers.is_empty()).then_some(self.layers.len() - 1))
                .ok_or_else(|| CoreError::new("layer_not_found", "no active layer available")),
            Some(LayerRef::Id { id }) => self
                .layers
                .iter()
                .position(|layer| &layer.id == id)
                .ok_or_else(|| {
                    CoreError::new("layer_not_found", format!("layer id not found: {id}"))
                }),
            Some(LayerRef::Name { name }) => self
                .layers
                .iter()
                .position(|layer| &layer.name == name)
                .ok_or_else(|| {
                    CoreError::new("layer_not_found", format!("layer name not found: {name}"))
                }),
            Some(LayerRef::Index { index }) => {
                if *index < self.layers.len() {
                    Ok(*index)
                } else {
                    Err(CoreError::new(
                        "layer_not_found",
                        format!("layer index out of range: {index}"),
                    ))
                }
            }
        }
    }

    fn map_color(
        &self,
        color: Rgba8,
        quantization: QuantizationMode,
        warnings: &mut Vec<OperationWarning>,
    ) -> Result<Rgba8, CoreError> {
        if self.palette.mode != PaletteMode::Restricted {
            return Ok(color);
        }
        if self.palette.colors.is_empty() {
            return Err(CoreError::new(
                "palette_empty",
                "palette is restricted but contains no colors",
            ));
        }
        if color.a == 0 {
            return Ok(color);
        }
        if self.palette.colors.iter().any(|entry| entry.color == color) {
            return Ok(color);
        }
        match quantization {
            QuantizationMode::Reject => Err(CoreError::new(
                "palette_rejected",
                format!(
                    "color {} is not in the restricted palette",
                    color.to_hex(true)
                ),
            )),
            QuantizationMode::Quantize => {
                let nearest = self
                    .palette
                    .colors
                    .iter()
                    .min_by_key(|entry| color_distance_squared(entry.color, color))
                    .map(|entry| entry.color)
                    .ok_or_else(|| {
                        CoreError::new(
                            "palette_empty",
                            "palette quantization needs at least one color",
                        )
                    })?;
                warnings.push(OperationWarning {
                    code: "color_quantized".to_owned(),
                    message: format!(
                        "{} quantized to {}",
                        color.to_hex(true),
                        nearest.to_hex(true)
                    ),
                });
                Ok(nearest)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct BatchOutcome {
    pub document: Document,
    pub changed_bbox: Option<Rect>,
    pub warnings: Vec<OperationWarning>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreError {
    pub code: String,
    pub message: String,
    pub op_index: Option<usize>,
}

impl CoreError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            op_index: None,
        }
    }

    pub fn with_op_index(mut self, op_index: usize) -> Self {
        self.op_index = Some(op_index);
        self
    }
}

impl Display for CoreError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CoreError {}

pub fn apply_batch(
    document: &Document,
    batch: &OperationBatch,
    asset_root: Option<&Path>,
) -> Result<BatchOutcome, CoreError> {
    let mut doc = document.clone();
    let mut tracker = ChangeTracker::default();
    let mut warnings = Vec::new();
    for (index, operation) in batch.ops.iter().enumerate() {
        apply_operation(
            &mut doc,
            operation,
            &batch.options,
            asset_root,
            &mut tracker,
            &mut warnings,
        )
        .map_err(|error| error.with_op_index(index))?;
    }
    Ok(BatchOutcome {
        document: doc,
        changed_bbox: tracker.rect,
        warnings,
    })
}

fn apply_operation(
    doc: &mut Document,
    operation: &Operation,
    options: &BatchOptions,
    asset_root: Option<&Path>,
    tracker: &mut ChangeTracker,
    warnings: &mut Vec<OperationWarning>,
) -> Result<(), CoreError> {
    match operation {
        Operation::AddLayer {
            name,
            visible,
            opacity,
        } => {
            let id = doc.generate_layer_id();
            let mut layer = Layer::blank(id.clone(), name.clone(), doc.size);
            layer.visible = *visible;
            layer.opacity = *opacity;
            doc.layers.push(layer);
            doc.active_layer_id = Some(id);
        }
        Operation::RemoveLayer { layer } => {
            if doc.layers.len() <= 1 {
                return Err(CoreError::new(
                    "invalid_operation",
                    "cannot remove the last remaining layer",
                ));
            }
            let layer_index = doc.resolve_layer_index(Some(layer))?;
            tracker.include_rect(Rect {
                x: 0,
                y: 0,
                width: doc.size.width,
                height: doc.size.height,
            });
            let removed = doc.layers.remove(layer_index);
            if doc.active_layer_id.as_ref() == Some(&removed.id) {
                doc.active_layer_id = doc
                    .layers
                    .get(layer_index.saturating_sub(1))
                    .map(|layer| layer.id.clone());
            }
        }
        Operation::RenameLayer { layer, name } => {
            let layer_index = doc.resolve_layer_index(Some(layer))?;
            doc.layers[layer_index].name = name.clone();
        }
        Operation::ReorderLayer { layer, to_index } => {
            let layer_index = doc.resolve_layer_index(Some(layer))?;
            if *to_index >= doc.layers.len() {
                return Err(CoreError::new(
                    "invalid_operation",
                    format!("reorder target out of range: {to_index}"),
                ));
            }
            let layer = doc.layers.remove(layer_index);
            doc.layers.insert(*to_index, layer);
            tracker.include_rect(full_rect(doc.size));
        }
        Operation::SetLayerVisibility { layer, visible } => {
            let layer_index = doc.resolve_layer_index(Some(layer))?;
            doc.layers[layer_index].visible = *visible;
            tracker.include_rect(full_rect(doc.size));
        }
        Operation::SetLayerOpacity { layer, opacity } => {
            let layer_index = doc.resolve_layer_index(Some(layer))?;
            doc.layers[layer_index].opacity = *opacity;
            tracker.include_rect(full_rect(doc.size));
        }
        Operation::SetPixel {
            layer,
            x,
            y,
            color,
            quantization,
        } => {
            let color = doc.map_color(
                *color,
                quantization.unwrap_or(options.default_quantization),
                warnings,
            )?;
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            set_pixel(
                &mut doc.layers[layer_index],
                doc.size,
                *x as i32,
                *y as i32,
                color,
                tracker,
            )?;
        }
        Operation::DrawLine {
            layer,
            from,
            to,
            color,
            quantization,
        } => {
            let color = doc.map_color(
                *color,
                quantization.unwrap_or(options.default_quantization),
                warnings,
            )?;
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            draw_line(
                &mut doc.layers[layer_index],
                doc.size,
                *from,
                *to,
                color,
                tracker,
            )?;
        }
        Operation::DrawRect {
            layer,
            rect,
            color,
            quantization,
        } => {
            let color = doc.map_color(
                *color,
                quantization.unwrap_or(options.default_quantization),
                warnings,
            )?;
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            draw_rect(
                &mut doc.layers[layer_index],
                doc.size,
                *rect,
                color,
                tracker,
            )?;
        }
        Operation::FillRect {
            layer,
            rect,
            color,
            quantization,
        } => {
            let color = doc.map_color(
                *color,
                quantization.unwrap_or(options.default_quantization),
                warnings,
            )?;
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            fill_rect(
                &mut doc.layers[layer_index],
                doc.size,
                *rect,
                color,
                tracker,
            )?;
        }
        Operation::FloodFill {
            layer,
            start,
            color,
            quantization,
        } => {
            let color = doc.map_color(
                *color,
                quantization.unwrap_or(options.default_quantization),
                warnings,
            )?;
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            flood_fill(
                &mut doc.layers[layer_index],
                doc.size,
                *start,
                color,
                tracker,
            )?;
        }
        Operation::ReplaceColor {
            layer,
            from,
            to,
            quantization,
        } => {
            let to = doc.map_color(
                *to,
                quantization.unwrap_or(options.default_quantization),
                warnings,
            )?;
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            replace_color(&mut doc.layers[layer_index], doc.size, *from, to, tracker);
        }
        Operation::ClearLayer { layer } => {
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            clear_layer(&mut doc.layers[layer_index], doc.size, tracker);
        }
        Operation::ResizeCanvas {
            width,
            height,
            anchor,
        } => {
            resize_canvas(
                doc,
                Size {
                    width: *width,
                    height: *height,
                },
                *anchor,
                tracker,
            )?;
        }
        Operation::SetPalette { palette } => {
            doc.palette = palette.clone();
        }
        Operation::MoveRegion {
            layer,
            rect,
            dx,
            dy,
            clear_source,
        } => {
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            move_region(
                &mut doc.layers[layer_index],
                doc.size,
                *rect,
                *dx,
                *dy,
                *clear_source,
                tracker,
            )?;
        }
        Operation::FlipRegion { layer, rect, axis } => {
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            flip_region(
                &mut doc.layers[layer_index],
                doc.size,
                *rect,
                *axis,
                tracker,
            )?;
        }
        Operation::EraseRect { layer, rect } => {
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            fill_rect(
                &mut doc.layers[layer_index],
                doc.size,
                *rect,
                Rgba8::TRANSPARENT,
                tracker,
            )?;
        }
        Operation::PasteImage { layer, x, y, path } => {
            let layer_index = doc.resolve_layer_index(layer.as_ref())?;
            paste_image(
                &mut doc.layers[layer_index],
                doc.size,
                *x,
                *y,
                resolve_asset_path(asset_root, path),
                tracker,
            )?;
        }
    }
    Ok(())
}

fn resolve_asset_path(asset_root: Option<&Path>, path: &str) -> PathBuf {
    let provided = PathBuf::from(path);
    if provided.is_absolute() {
        return provided;
    }
    asset_root
        .map(|root| root.join(provided.clone()))
        .unwrap_or(provided)
}

#[derive(Debug, Default)]
struct ChangeTracker {
    rect: Option<Rect>,
}

impl ChangeTracker {
    fn include_point(&mut self, x: i32, y: i32) {
        self.include_rect(Rect {
            x,
            y,
            width: 1,
            height: 1,
        });
    }

    fn include_rect(&mut self, rect: Rect) {
        if rect.is_empty() {
            return;
        }
        self.rect = Some(match self.rect {
            Some(current) => current.union(rect),
            None => rect,
        });
    }
}

fn full_rect(size: Size) -> Rect {
    Rect {
        x: 0,
        y: 0,
        width: size.width,
        height: size.height,
    }
}

fn pixel_index(size: Size, x: i32, y: i32) -> Result<usize, CoreError> {
    if x < 0 || y < 0 || x >= size.width as i32 || y >= size.height as i32 {
        return Err(CoreError::new(
            "coordinate_out_of_bounds",
            format!("coordinate out of bounds: ({x}, {y})"),
        ));
    }
    Ok(y as usize * size.width as usize + x as usize)
}

fn get_pixel(layer: &Layer, size: Size, x: i32, y: i32) -> Option<Rgba8> {
    pixel_index(size, x, y)
        .ok()
        .and_then(|index| layer.pixels.get(index).copied())
}

fn set_pixel(
    layer: &mut Layer,
    size: Size,
    x: i32,
    y: i32,
    color: Rgba8,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    let index = pixel_index(size, x, y)?;
    layer.pixels[index] = color;
    tracker.include_point(x, y);
    Ok(())
}

fn draw_line(
    layer: &mut Layer,
    size: Size,
    from: Point,
    to: Point,
    color: Rgba8,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    let mut x0 = from.x;
    let mut y0 = from.y;
    let x1 = to.x;
    let y1 = to.y;
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut error = dx + dy;

    loop {
        set_pixel(layer, size, x0, y0, color, tracker)?;
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * error;
        if e2 >= dy {
            error += dy;
            x0 += sx;
        }
        if e2 <= dx {
            error += dx;
            y0 += sy;
        }
    }
    Ok(())
}

fn draw_rect(
    layer: &mut Layer,
    size: Size,
    rect: Rect,
    color: Rgba8,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    if rect.is_empty() {
        return Ok(());
    }
    let x1 = rect.max_x() - 1;
    let y1 = rect.max_y() - 1;
    draw_line(
        layer,
        size,
        Point {
            x: rect.x,
            y: rect.y,
        },
        Point { x: x1, y: rect.y },
        color,
        tracker,
    )?;
    draw_line(
        layer,
        size,
        Point { x: rect.x, y: y1 },
        Point { x: x1, y: y1 },
        color,
        tracker,
    )?;
    draw_line(
        layer,
        size,
        Point {
            x: rect.x,
            y: rect.y,
        },
        Point { x: rect.x, y: y1 },
        color,
        tracker,
    )?;
    draw_line(
        layer,
        size,
        Point { x: x1, y: rect.y },
        Point { x: x1, y: y1 },
        color,
        tracker,
    )
}

fn fill_rect(
    layer: &mut Layer,
    size: Size,
    rect: Rect,
    color: Rgba8,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    let clipped = clip_rect(rect, size).ok_or_else(|| {
        CoreError::new(
            "coordinate_out_of_bounds",
            "rectangle does not intersect the canvas",
        )
    })?;
    for y in clipped.y..clipped.max_y() {
        for x in clipped.x..clipped.max_x() {
            let index = pixel_index(size, x, y)?;
            layer.pixels[index] = color;
        }
    }
    tracker.include_rect(clipped);
    Ok(())
}

fn flood_fill(
    layer: &mut Layer,
    size: Size,
    start: Point,
    color: Rgba8,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    let index = pixel_index(size, start.x, start.y)?;
    let target = layer.pixels[index];
    if target == color {
        return Ok(());
    }

    let mut queue = VecDeque::from([start]);
    while let Some(point) = queue.pop_front() {
        if point.x < 0
            || point.y < 0
            || point.x >= size.width as i32
            || point.y >= size.height as i32
        {
            continue;
        }
        let index = pixel_index(size, point.x, point.y)?;
        if layer.pixels[index] != target {
            continue;
        }
        layer.pixels[index] = color;
        tracker.include_point(point.x, point.y);
        queue.push_back(Point {
            x: point.x + 1,
            y: point.y,
        });
        queue.push_back(Point {
            x: point.x - 1,
            y: point.y,
        });
        queue.push_back(Point {
            x: point.x,
            y: point.y + 1,
        });
        queue.push_back(Point {
            x: point.x,
            y: point.y - 1,
        });
    }
    Ok(())
}

fn replace_color(
    layer: &mut Layer,
    size: Size,
    from: Rgba8,
    to: Rgba8,
    tracker: &mut ChangeTracker,
) {
    for (index, pixel) in layer.pixels.iter_mut().enumerate() {
        if *pixel == from {
            *pixel = to;
            let x = (index % size.width as usize) as i32;
            let y = (index / size.width as usize) as i32;
            tracker.include_point(x, y);
        }
    }
}

fn clear_layer(layer: &mut Layer, size: Size, tracker: &mut ChangeTracker) {
    for pixel in &mut layer.pixels {
        *pixel = Rgba8::TRANSPARENT;
    }
    tracker.include_rect(full_rect(size));
}

fn resize_canvas(
    doc: &mut Document,
    new_size: Size,
    anchor: ResizeAnchor,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    if new_size.width == 0 || new_size.height == 0 {
        return Err(CoreError::new(
            "invalid_canvas_size",
            "canvas width and height must be greater than zero",
        ));
    }
    let (offset_x, offset_y) = match anchor {
        ResizeAnchor::TopLeft => (0, 0),
        ResizeAnchor::Center => (
            (new_size.width as i32 - doc.size.width as i32) / 2,
            (new_size.height as i32 - doc.size.height as i32) / 2,
        ),
    };

    for layer in &mut doc.layers {
        let mut next = vec![Rgba8::TRANSPARENT; new_size.pixel_count()];
        for y in 0..doc.size.height as i32 {
            for x in 0..doc.size.width as i32 {
                let dst_x = x + offset_x;
                let dst_y = y + offset_y;
                if dst_x >= 0
                    && dst_y >= 0
                    && dst_x < new_size.width as i32
                    && dst_y < new_size.height as i32
                {
                    let src = pixel_index(doc.size, x, y)?;
                    let dst = pixel_index(new_size, dst_x, dst_y)?;
                    next[dst] = layer.pixels[src];
                }
            }
        }
        layer.pixels = next;
    }
    doc.size = new_size;
    tracker.include_rect(full_rect(new_size));
    Ok(())
}

fn move_region(
    layer: &mut Layer,
    size: Size,
    rect: Rect,
    dx: i32,
    dy: i32,
    clear_source: bool,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    let clipped = clip_rect(rect, size).ok_or_else(|| {
        CoreError::new(
            "coordinate_out_of_bounds",
            "region does not intersect the canvas",
        )
    })?;
    let mut temp = Vec::with_capacity((clipped.width * clipped.height) as usize);
    for y in clipped.y..clipped.max_y() {
        for x in clipped.x..clipped.max_x() {
            temp.push(get_pixel(layer, size, x, y).unwrap_or(Rgba8::TRANSPARENT));
        }
    }
    if clear_source {
        fill_rect(layer, size, clipped, Rgba8::TRANSPARENT, tracker)?;
    }
    let mut cursor = 0usize;
    for y in clipped.y..clipped.max_y() {
        for x in clipped.x..clipped.max_x() {
            let dst_x = x + dx;
            let dst_y = y + dy;
            if dst_x >= 0 && dst_y >= 0 && dst_x < size.width as i32 && dst_y < size.height as i32 {
                let index = pixel_index(size, dst_x, dst_y)?;
                layer.pixels[index] = temp[cursor];
                tracker.include_point(dst_x, dst_y);
            }
            cursor += 1;
        }
    }
    Ok(())
}

fn flip_region(
    layer: &mut Layer,
    size: Size,
    rect: Rect,
    axis: FlipAxis,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    let clipped = clip_rect(rect, size).ok_or_else(|| {
        CoreError::new(
            "coordinate_out_of_bounds",
            "region does not intersect the canvas",
        )
    })?;
    let mut temp = Vec::with_capacity((clipped.width * clipped.height) as usize);
    for y in clipped.y..clipped.max_y() {
        for x in clipped.x..clipped.max_x() {
            temp.push(get_pixel(layer, size, x, y).unwrap_or(Rgba8::TRANSPARENT));
        }
    }
    for y in 0..clipped.height as i32 {
        for x in 0..clipped.width as i32 {
            let src_index = (y as u32 * clipped.width + x as u32) as usize;
            let dst_x = match axis {
                FlipAxis::Horizontal => clipped.x + clipped.width as i32 - 1 - x,
                FlipAxis::Vertical => clipped.x + x,
            };
            let dst_y = match axis {
                FlipAxis::Horizontal => clipped.y + y,
                FlipAxis::Vertical => clipped.y + clipped.height as i32 - 1 - y,
            };
            let index = pixel_index(size, dst_x, dst_y)?;
            layer.pixels[index] = temp[src_index];
            tracker.include_point(dst_x, dst_y);
        }
    }
    Ok(())
}

fn paste_image(
    layer: &mut Layer,
    size: Size,
    x: i32,
    y: i32,
    path: PathBuf,
    tracker: &mut ChangeTracker,
) -> Result<(), CoreError> {
    let image = ImageReader::open(&path)
        .map_err(|error| {
            CoreError::new(
                "asset_open_failed",
                format!("failed to open image {}: {error}", path.display()),
            )
        })?
        .decode()
        .map_err(|error| {
            CoreError::new(
                "asset_decode_failed",
                format!("failed to decode image {}: {error}", path.display()),
            )
        })?
        .to_rgba8();

    for src_y in 0..image.height() as i32 {
        for src_x in 0..image.width() as i32 {
            let dst_x = x + src_x;
            let dst_y = y + src_y;
            if dst_x >= 0 && dst_y >= 0 && dst_x < size.width as i32 && dst_y < size.height as i32 {
                let pixel = image.get_pixel(src_x as u32, src_y as u32);
                let index = pixel_index(size, dst_x, dst_y)?;
                layer.pixels[index] = Rgba8 {
                    r: pixel.0[0],
                    g: pixel.0[1],
                    b: pixel.0[2],
                    a: pixel.0[3],
                };
                tracker.include_point(dst_x, dst_y);
            }
        }
    }
    Ok(())
}

fn clip_rect(rect: Rect, size: Size) -> Option<Rect> {
    if rect.is_empty() {
        return None;
    }
    let left = rect.x.max(0);
    let top = rect.y.max(0);
    let right = rect.max_x().min(size.width as i32);
    let bottom = rect.max_y().min(size.height as i32);
    if left >= right || top >= bottom {
        return None;
    }
    Some(Rect {
        x: left,
        y: top,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    })
}

fn apply_layer_opacity(color: Rgba8, opacity: u8) -> Rgba8 {
    let alpha = color.a as u16 * opacity as u16 / 255;
    Rgba8 {
        a: alpha as u8,
        ..color
    }
}

fn blend_rgba(bottom: Rgba8, top: Rgba8) -> Rgba8 {
    let top_a = top.a as f32 / 255.0;
    let bottom_a = bottom.a as f32 / 255.0;
    let out_a = top_a + bottom_a * (1.0 - top_a);
    if out_a <= f32::EPSILON {
        return Rgba8::TRANSPARENT;
    }

    let blend = |top_channel: u8, bottom_channel: u8| -> u8 {
        let top_channel = top_channel as f32 / 255.0;
        let bottom_channel = bottom_channel as f32 / 255.0;
        (((top_channel * top_a + bottom_channel * bottom_a * (1.0 - top_a)) / out_a) * 255.0)
            .round()
            .clamp(0.0, 255.0) as u8
    };

    Rgba8 {
        r: blend(top.r, bottom.r),
        g: blend(top.g, bottom.g),
        b: blend(top.b, bottom.b),
        a: (out_a * 255.0).round().clamp(0.0, 255.0) as u8,
    }
}

fn color_distance_squared(left: Rgba8, right: Rgba8) -> u32 {
    let dr = left.r as i32 - right.r as i32;
    let dg = left.g as i32 - right.g as i32;
    let db = left.b as i32 - right.b as i32;
    let da = left.a as i32 - right.a as i32;
    (dr * dr + dg * dg + db * db + da * da) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use pixel_ops::{Operation, OperationBatch, Rect};

    #[test]
    fn draw_line_writes_diagonal() {
        let document = Document::new(Size {
            width: 4,
            height: 4,
        });
        let batch = OperationBatch {
            ops: vec![Operation::DrawLine {
                layer: None,
                from: Point { x: 0, y: 0 },
                to: Point { x: 3, y: 3 },
                color: Rgba8::BLACK,
                quantization: None,
            }],
            options: BatchOptions::default(),
        };
        let outcome = apply_batch(&document, &batch, None).expect("batch should apply");
        let layer = &outcome.document.layers[0];
        for coordinate in 0..4 {
            let index = pixel_index(document.size, coordinate, coordinate).expect("in bounds");
            assert_eq!(layer.pixels[index], Rgba8::BLACK);
        }
    }

    #[test]
    fn flood_fill_only_changes_connected_region() {
        let document = Document::new(Size {
            width: 3,
            height: 3,
        });
        let batch = OperationBatch {
            ops: vec![
                Operation::FillRect {
                    layer: None,
                    rect: Rect {
                        x: 0,
                        y: 0,
                        width: 3,
                        height: 3,
                    },
                    color: Rgba8 {
                        r: 255,
                        g: 255,
                        b: 255,
                        a: 255,
                    },
                    quantization: None,
                },
                Operation::SetPixel {
                    layer: None,
                    x: 1,
                    y: 1,
                    color: Rgba8::BLACK,
                    quantization: None,
                },
                Operation::FloodFill {
                    layer: None,
                    start: Point { x: 0, y: 0 },
                    color: Rgba8 {
                        r: 255,
                        g: 0,
                        b: 0,
                        a: 255,
                    },
                    quantization: None,
                },
            ],
            options: BatchOptions::default(),
        };
        let outcome = apply_batch(&document, &batch, None).expect("batch should apply");
        let center = pixel_index(document.size, 1, 1).expect("in bounds");
        assert_eq!(outcome.document.layers[0].pixels[center], Rgba8::BLACK);
    }

    #[test]
    fn restricted_palette_rejects_unknown_colors() {
        let mut document = Document::new(Size {
            width: 2,
            height: 2,
        });
        document.palette.mode = PaletteMode::Restricted;
        document.palette.colors.push(pixel_ops::PaletteColor {
            color: Rgba8::BLACK,
            name: Some("black".to_owned()),
        });
        let batch = OperationBatch {
            ops: vec![Operation::SetPixel {
                layer: None,
                x: 0,
                y: 0,
                color: Rgba8 {
                    r: 12,
                    g: 24,
                    b: 36,
                    a: 255,
                },
                quantization: None,
            }],
            options: BatchOptions::default(),
        };
        let error = apply_batch(&document, &batch, None).expect_err("should reject color");
        assert_eq!(error.code, "palette_rejected");
    }
}
