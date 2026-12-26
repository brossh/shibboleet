//! Frames and blocks are drawn as shapes: taken from a font they leave gaps
//! between the cells as soon as the lines are a little apart.

use egui::{pos2, vec2, Color32, CornerRadius, Pos2, Rect, Shape, Stroke};

/// Up, right, down, left: 0 nothing, 1 light, 2 heavy.
fn arms(c: char) -> Option<[u8; 4]> {
    Some(match c {
        '─' => [0, 1, 0, 1],
        '━' => [0, 2, 0, 2],
        '│' => [1, 0, 1, 0],
        '┃' => [2, 0, 2, 0],
        '┌' => [0, 1, 1, 0],
        '┏' => [0, 2, 2, 0],
        '┐' => [0, 0, 1, 1],
        '┓' => [0, 0, 2, 2],
        '└' => [1, 1, 0, 0],
        '┗' => [2, 2, 0, 0],
        '┘' => [1, 0, 0, 1],
        '┛' => [2, 0, 0, 2],
        '├' => [1, 1, 1, 0],
        '┣' => [2, 2, 2, 0],
        '┤' => [1, 0, 1, 1],
        '┫' => [2, 0, 2, 2],
        '┬' => [0, 1, 1, 1],
        '┳' => [0, 2, 2, 2],
        '┴' => [1, 1, 0, 1],
        '┻' => [2, 2, 0, 2],
        '┼' => [1, 1, 1, 1],
        '╋' => [2, 2, 2, 2],
        '╴' => [0, 0, 0, 1],
        '╵' => [1, 0, 0, 0],
        '╶' => [0, 1, 0, 0],
        '╷' => [0, 0, 1, 0],
        _ => return None,
    })
}

fn double_arms(c: char) -> Option<[bool; 4]> {
    let arms = match c {
        '═' => [0, 1, 0, 1],
        '║' => [1, 0, 1, 0],
        '╔' => [0, 1, 1, 0],
        '╗' => [0, 0, 1, 1],
        '╚' => [1, 1, 0, 0],
        '╝' => [1, 0, 0, 1],
        '╠' => [1, 1, 1, 0],
        '╣' => [1, 0, 1, 1],
        '╦' => [0, 1, 1, 1],
        '╩' => [1, 1, 0, 1],
        '╬' => [1, 1, 1, 1],
        _ => return None,
    };
    Some(arms.map(|arm| arm == 1))
}

/// Parts of the cell, as (left, top, right, bottom) in eighths, and the opacity.
fn blocks(c: char) -> Option<(Vec<[u8; 4]>, f32)> {
    let code = c as u32;
    let quadrants = |set: [bool; 4]| {
        [[0, 0, 4, 4], [4, 0, 8, 4], [0, 4, 4, 8], [4, 4, 8, 8]]
            .into_iter()
            .zip(set)
            .filter_map(|(part, on)| on.then_some(part))
            .collect()
    };
    let (t, f) = (true, false);
    let parts = match c {
        '▀' => vec![[0, 0, 8, 4]],
        '▁'..='█' => vec![[0, 8 - (code - 0x2580) as u8, 8, 8]],
        '▉'..='▏' => vec![[0, 0, (0x2590 - code) as u8, 8]],
        '▐' => vec![[4, 0, 8, 8]],
        '░' => return Some((vec![[0, 0, 8, 8]], 0.25)),
        '▒' => return Some((vec![[0, 0, 8, 8]], 0.5)),
        '▓' => return Some((vec![[0, 0, 8, 8]], 0.75)),
        '▔' => vec![[0, 0, 8, 1]],
        '▕' => vec![[7, 0, 8, 8]],
        '▖' => quadrants([f, f, t, f]),
        '▗' => quadrants([f, f, f, t]),
        '▘' => quadrants([t, f, f, f]),
        '▙' => quadrants([t, f, t, t]),
        '▚' => quadrants([t, f, f, t]),
        '▛' => quadrants([t, t, t, f]),
        '▜' => quadrants([t, t, f, t]),
        '▝' => quadrants([f, t, f, f]),
        '▞' => quadrants([f, t, t, f]),
        '▟' => quadrants([f, t, t, t]),
        _ => return None,
    };
    Some((parts, 1.0))
}

pub fn is_block(c: char) -> bool {
    ('▀'..='▟').contains(&c)
}

/// Draws the character into `out`; `false` when it is one for the font.
pub fn draw(
    c: char,
    cell: Rect,
    color: Color32,
    pixels_per_point: f32,
    out: &mut Vec<Shape>,
) -> bool {
    if !('─'..='▟').contains(&c) {
        return false;
    }
    let snap = |v: f32| (v * pixels_per_point).round() / pixels_per_point;
    let mut fill = |min: Pos2, max: Pos2, color: Color32| {
        out.push(Shape::rect_filled(
            Rect::from_min_max(min, max),
            CornerRadius::ZERO,
            color,
        ));
    };
    if let Some((parts, opacity)) = blocks(c) {
        let at = |x: u8, y: u8| {
            pos2(
                snap(cell.min.x + cell.width() * f32::from(x) / 8.0),
                snap(cell.min.y + cell.height() * f32::from(y) / 8.0),
            )
        };
        for [left, top, right, bottom] in parts {
            fill(at(left, top), at(right, bottom), color.gamma_multiply(opacity));
        }
        return true;
    }
    let pixel = 1.0 / pixels_per_point;
    let light = snap(cell.width() * 0.13).max(pixel);
    // The left and top edge of a light line through the middle.
    let middle = pos2(
        snap(cell.center().x - light / 2.0),
        snap(cell.center().y - light / 2.0),
    );
    if let Some(arms) = arms(c) {
        let heavy = arms.contains(&2);
        let (from, to) = if heavy {
            (middle - vec2(light / 2.0, light / 2.0), light * 2.0)
        } else {
            (middle, light)
        };
        let end = from + vec2(to, to);
        let [up, right, down, left] = arms.map(|arm| arm > 0);
        if left || right {
            fill(
                pos2(if left { cell.min.x } else { from.x }, from.y),
                pos2(if right { cell.max.x } else { end.x }, end.y),
                color,
            );
        }
        if up || down {
            fill(
                pos2(from.x, if up { cell.min.y } else { from.y }),
                pos2(end.x, if down { cell.max.y } else { end.y }),
                color,
            );
        }
        return true;
    }
    if let Some([up, right, down, left]) = double_arms(c) {
        // Both rails keep this distance from the middle.
        let gap = light.max(snap(cell.width() * 0.16));
        // Where a rail begins, seen from the middle: `beside` is the arm on its
        // side, `across` the one that goes on behind the middle.
        let start = |beside: bool, across: bool| {
            if beside {
                gap
            } else if across {
                0.0
            } else {
                -gap
            }
        };
        for (sign, beside) in [(-1.0, up), (1.0, down)] {
            let y = middle.y + sign * gap;
            if right {
                let x = middle.x + start(beside, left);
                fill(pos2(x, y), pos2(cell.max.x, y + light), color);
            }
            if left {
                let x = middle.x + light - start(beside, right);
                fill(pos2(cell.min.x, y), pos2(x, y + light), color);
            }
        }
        for (sign, beside) in [(-1.0, left), (1.0, right)] {
            let x = middle.x + sign * gap;
            if down {
                let y = middle.y + start(beside, up);
                fill(pos2(x, y), pos2(x + light, cell.max.y), color);
            }
            if up {
                let y = middle.y + light - start(beside, down);
                fill(pos2(x, cell.min.y), pos2(x + light, y), color);
            }
        }
        return true;
    }
    // Which way the two ends of a rounded corner go.
    let (x, y) = match c {
        '╭' => (cell.max.x, cell.max.y),
        '╮' => (cell.min.x, cell.max.y),
        '╯' => (cell.min.x, cell.min.y),
        '╰' => (cell.max.x, cell.min.y),
        _ => return false,
    };
    let center = middle + vec2(light / 2.0, light / 2.0);
    let radius = cell.width() / 2.0;
    let side = pos2(center.x + radius * (x - center.x).signum(), center.y);
    let end = pos2(center.x, center.y + radius * (y - center.y).signum());
    let mut points = vec![pos2(x, center.y)];
    points.extend((0..=6).map(|step| {
        let t = step as f32 / 6.0;
        side.lerp(center, t).lerp(center.lerp(end, t), t)
    }));
    points.push(pos2(center.x, y));
    out.push(Shape::line(points, Stroke::new(light, color)));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_reach_the_edges_of_their_cell_and_letters_are_left_to_the_font() {
        let cell = Rect::from_min_size(pos2(10.0, 20.0), vec2(8.0, 19.0));
        let area = |c: char| {
            let mut out = Vec::new();
            assert!(draw(c, cell, Color32::WHITE, 1.0, &mut out), "{c}");
            out.iter().fold(Rect::NOTHING, |all, shape| match shape {
                Shape::Rect(r) => all.union(r.rect),
                _ => all,
            })
        };
        for c in ['│', '║', '┃', '├', '╠', '┼', '╬'] {
            assert_eq!((area(c).min.y, area(c).max.y), (20.0, 39.0), "{c}");
        }
        for c in ['─', '═', '━', '┬', '╩', '┼', '╬'] {
            assert_eq!((area(c).min.x, area(c).max.x), (10.0, 18.0), "{c}");
        }
        assert_eq!(area('█'), cell);
        assert_eq!(area('▏').width(), 1.0);
        assert!(draw('╭', cell, Color32::WHITE, 1.0, &mut Vec::new()));
        for c in ['a', '╱', '→'] {
            assert!(!draw(c, cell, Color32::WHITE, 1.0, &mut Vec::new()));
        }
    }
}
