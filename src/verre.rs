//! Le verre : fond, panneaux, boutons et liserés, sombres, en noir et blanc. Le même style que Pulse.
//! La lumière vient toujours d'en haut à gauche, et ressort faiblement en face, comme dans du verre épais.
use eframe::egui::{pos2, vec2, Color32, Mesh, Pos2, Rect, Shape, Vec2};

pub fn white(a: f32) -> Color32 {
    Color32::from_white_alpha((a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// Contour d'un rectangle arrondi, avec la direction vers l'extérieur en chaque point.
fn outline(r: Rect, radius: f32) -> Vec<(Pos2, Vec2)> {
    let k = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    let corners = [(pos2(r.left() + k, r.top() + k), 180.0f32), (pos2(r.right() - k, r.top() + k), 270.0), (pos2(r.right() - k, r.bottom() - k), 0.0), (pos2(r.left() + k, r.bottom() - k), 90.0)];
    let mut v = vec![];
    for (i, (c, from)) in corners.iter().enumerate() {
        for s in 0..=12 {
            let a = (from + 90.0 * s as f32 / 12.0).to_radians();
            let n = vec2(a.cos(), a.sin());
            v.push((*c + n * k, n));
        }
        // Les bords droits sont découpés, pour que la lumière y glisse.
        let (a, n) = v[v.len() - 1];
        let (c, from) = corners[(i + 1) % 4];
        let b = c + vec2(from.to_radians().cos(), from.to_radians().sin()) * k;
        v.extend((1..10).map(|j| (a.lerp(b, j as f32 / 10.0), n)));
    }
    v
}

/// Bande qui suit le contour, d'un écart à l'autre, avec une couleur de chaque côté.
fn band(m: &mut Mesh, edge: &[(Pos2, Vec2)], from: f32, to: f32, color: impl Fn(usize) -> (Color32, Color32)) {
    let start = m.vertices.len() as u32;
    for (i, (q, n)) in edge.iter().enumerate() {
        let (a, b) = color(i);
        m.colored_vertex(*q + *n * from, a);
        m.colored_vertex(*q + *n * to, b);
    }
    let n = edge.len() as u32;
    for i in 0..n {
        let (a, b) = (start + 2 * i, start + 2 * ((i + 1) % n));
        m.add_triangle(a, a + 1, b);
        m.add_triangle(a + 1, b + 1, b);
    }
}

/// Remplit la forme avec une couleur qui dépend de l'endroit, et un bord adouci.
fn fill(edge: &[(Pos2, Vec2)], center: Pos2, color: impl Fn(Pos2) -> Color32) -> Shape {
    let mut m = Mesh::default();
    m.colored_vertex(center, color(center));
    for (q, n) in edge {
        m.colored_vertex(*q - *n * 0.5, color(*q));
    }
    let n = edge.len() as u32;
    (0..n).for_each(|i| m.add_triangle(0, 1 + i, 1 + (i + 1) % n));
    band(&mut m, edge, -0.5, 0.5, |i| (color(edge[i].0), Color32::TRANSPARENT));
    Shape::mesh(m)
}

/// Liseré lumineux.
pub fn rim(r: Rect, radius: f32, strength: f32) -> Shape {
    let edge = outline(r.shrink(0.6), radius);
    let light = vec2(-0.55, -0.83);
    let shine = |i: usize| {
        let (a, n) = edge[i];
        let across = ((a.x - r.left()) / r.width()).clamp(0.0, 1.0);
        let d = n.dot(light);
        let glow = if d > 0.0 { d * d * (0.50 - 0.34 * across) } else { d * d * 0.20 * across };
        white((0.07 + glow) * strength)
    };
    let mut m = Mesh::default();
    band(&mut m, &edge, 0.9, 0.35, |i| (Color32::TRANSPARENT, shine(i)));
    band(&mut m, &edge, 0.35, -0.35, |i| (shine(i), shine(i)));
    band(&mut m, &edge, -0.35, -1.0, |i| (shine(i), Color32::TRANSPARENT));
    Shape::mesh(m)
}

/// Couleur du haut du fond : la barre de titre de Windows prend la même.
pub const TOP: [u8; 3] = [17, 18, 21];

/// Fond de la fenêtre : presque noir, avec deux lueurs que le verre laisse passer.
pub fn backdrop(r: Rect) -> Shape {
    const N: u32 = 18;
    let mut m = Mesh::default();
    for y in 0..=N {
        for x in 0..=N {
            let (u, v) = (x as f32 / N as f32, y as f32 / N as f32);
            let base = |a: f32, b: f32| a + (b - a) * v.powf(0.7);
            let near = |cx: f32, cy: f32, size: f32| (1.0 - ((u - cx).powi(2) + (v - cy).powi(2)).sqrt() / size).max(0.0).powi(2);
            // Nulle tout en haut, pour se fondre avec la barre de titre.
            let glow = (near(0.12, 0.20, 0.75) * 32.0 + near(0.95, 0.88, 0.62) * 24.0) * (v * 7.0).min(1.0);
            let c = |a: u8, b: f32| (base(a as f32, b) + glow) as u8;
            m.colored_vertex(pos2(r.left() + r.width() * u, r.top() + r.height() * v), Color32::from_rgb(c(TOP[0], 6.0), c(TOP[1], 7.0), c(TOP[2], 9.0)));
        }
    }
    for y in 0..N {
        for x in 0..N {
            let i = y * (N + 1) + x;
            m.add_triangle(i, i + 1, i + N + 1);
            m.add_triangle(i + 1, i + N + 2, i + N + 1);
        }
    }
    Shape::mesh(m)
}

/// Panneau posé sur le fond. `hover` : de 0 à 1, quand la souris est dessus.
pub fn panel(r: Rect, radius: f32, hover: f32) -> Vec<Shape> {
    let mut v: Vec<Shape> = (1..=7).map(|i| Shape::rect_filled(r.expand(i as f32 * 1.6).translate(vec2(0.0, 3.0)), radius + i as f32 * 1.6, Color32::from_black_alpha(11))).collect();
    let edge = outline(r, radius);
    v.push(fill(&edge, r.center(), |q| white(0.100 - 0.045 * (q.y - r.top()) / r.height() + 0.035 * hover)));
    // Reflet : une nappe de lumière en haut à gauche, qui s'éteint.
    v.push(fill(&outline(r.shrink(1.0), radius - 1.0), r.left_top() + vec2(r.width() * 0.26, r.height() * 0.30), |q| white((0.075 - 0.095 * ((q - r.left_top()) / r.size()).length()).max(0.0))));
    v.push(rim(r, radius, 1.0 + 0.5 * hover));
    v
}

/// Verre blanc : l'action principale.
pub fn bright(r: Rect, hover: f32, dim: f32) -> Vec<Shape> {
    let k = r.height() / 2.0;
    let mut v: Vec<Shape> = (1..=6).map(|i| Shape::rect_filled(r.expand(i as f32 * 1.1), k + i as f32 * 1.1, white((0.010 + 0.014 * hover) * dim))).collect();
    v.push(fill(&outline(r, k), r.center(), |q| white((0.96 - 0.20 * (q.y - r.top()) / r.height() + 0.10 * hover).min(1.0) * dim)));
    v.push(rim(r, k, 1.3 * dim));
    v
}

/// Verre sombre : les autres boutons.
pub fn dark(r: Rect, hover: f32, dim: f32) -> Vec<Shape> {
    let k = r.height() / 2.0;
    vec![fill(&outline(r, k), r.center(), |q| white((0.125 - 0.055 * (q.y - r.top()) / r.height() + 0.07 * hover) * dim)), rim(r, k, (1.0 + 0.4 * hover) * dim)]
}
