//! Where a maximised window ends and the strip of the bar begins, two pictures meet in a hard line. The seam lays two
//! things over it. The *edge* is a live blur of both, whole on the line and running out on either side, so one melts into
//! the other. The *spill* lets the colours of the window run down into the strip: its last part alone, blurred so far that
//! it comes out over the line, which fades towards the edge of the screen.
use crate::effect::Effect;
use crate::glass::fade;
use crate::{Gfx, Layer};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;
use windows::core::*;
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::UI::Composition::*;
use windows_numerics::{Vector2, Vector3};

/// How much of the window the spill looks at, and where that ends: right at the line the blur of the system has already
/// taken in what lies on the other side. In units of the interface.
const LEAD: f32 = 170.0;
const CLEAR: f32 = 24.0;
/// How far its colours run. They get thinner on the way, which is undone: all of the strip is covered, and only the mask
/// decides how much of that is seen.
const RUN: f32 = 70.0;

/// Where the line is. In physical pixels of the overlay, except for `scale`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub width: f32,
    pub y: f32,
    /// From there to the edge of the screen.
    pub strip: f32,
    /// How much of the window is touched.
    pub reach: f32,
    /// The strip is above the line and not below it.
    pub top: bool,
    pub scale: f32,
}

/// Something behind the window, seen through a mask. A mask is a picture one pixel wide.
struct Veil {
    visual: SpriteVisual,
    mask: Layer,
}
impl Veil {
    fn new(gfx: &Rc<Gfx>) -> Result<Veil> {
        Ok(Veil { visual: gfx.compositor.CreateSpriteVisual()?, mask: gfx.layer()? })
    }
    /// Cover the part from `above` the line to the edge of the screen. `most` is seen on the line, and nothing after `rest`.
    fn cover(&self, l: &Line, above: f32, most: f32, rest: f32) -> Result<()> {
        let rows = veil((above + l.strip).round().max(1.0) as u32, above, l.reach, most, rest);
        self.visual.SetOffset(Vector3 { X: 0.0, Y: l.y - if l.top { l.strip } else { above }, Z: 0.0 })?;
        self.visual.SetSize(Vector2 { X: l.width, Y: rows.len() as f32 })?;
        paint(&self.mask, rows, l.top)
    }
}
fn paint(mask: &Layer, mut rows: Vec<f32>, top: bool) -> Result<()> {
    if top {
        rows.reverse();
    }
    let px: Vec<u8> = rows.iter().flat_map(|a| [(a * 255.0).round() as u8; 4]).collect();
    mask.paint(1.0, rows.len() as f32, 1.0, |p| p.raw(1, rows.len() as u32, &px))?;
    mask.stretch()
}
fn source(name: &HSTRING) -> Result<IGraphicsEffectSource> {
    CompositionEffectSourceParameter::Create(name)?.cast()
}

pub struct Seam {
    gfx: Rc<Gfx>,
    /// The part of the spill's picture that is the window and nothing else.
    body: Layer,
    pub visual: ContainerVisual,
    edge: Veil,
    spill: Veil,
    line: Cell<Option<(Line, f32)>>,
    level: Cell<f32>,
}

impl Seam {
    pub fn new(gfx: &Rc<Gfx>) -> Result<Seam> {
        let c = &gfx.compositor;
        let (edge, spill) = (Veil::new(gfx)?, Veil::new(gfx)?);
        let brush = c.CreateEffectFactory(&Effect::masked(source(h!("behind"))?, source(h!("mask"))?))?.CreateBrush()?;
        brush.SetSourceParameter(h!("behind"), &c.CreateHostBackdropBrush()?)?;
        brush.SetSourceParameter(h!("mask"), edge.mask.brush())?;
        edge.visual.SetBrush(&brush)?;
        let visual = c.CreateContainerVisual()?;
        visual.Children()?.InsertAtTop(&edge.visual)?;
        visual.Children()?.InsertAtTop(&spill.visual)?;
        visual.SetOpacity(0.0)?;
        visual.SetIsVisible(false)?;
        Ok(Seam { gfx: gfx.clone(), body: gfx.layer()?, visual, edge, spill, line: Cell::new(None), level: Cell::new(0.0) })
    }
    /// `spill` is how far the colours of the window run into the strip. At 1 they reach the edge of the screen.
    pub fn shape(&self, l: Line, spill: f32) -> Result<()> {
        let was = self.line.get();
        if was == Some((l, spill)) {
            return Ok(());
        }
        // It has run out a little before the edge of the screen.
        self.edge.cover(&l, l.reach, 1.0, l.strip * 0.92)?;
        let lead = (LEAD * l.scale).round().max(l.reach);
        let (most, rest) = runs(spill);
        self.spill.cover(&l, lead, most, l.strip * rest)?;
        // Only the mask knows about the reach.
        if was.map(|w| Line { reach: l.reach, ..w.0 }) != Some(l) {
            let body = (0..(lead + l.strip).round() as u32).map(|y| ((y as f32) < lead - CLEAR * l.scale) as u8 as f32).collect();
            paint(&self.body, body, l.top)?;
            self.spill.visual.SetBrush(&self.running(l.scale)?)?;
        }
        self.line.set(Some((l, spill)));
        Ok(())
    }
    fn running(&self, scale: f32) -> Result<CompositionEffectBrush> {
        let c = &self.gfx.compositor;
        let body: IGraphicsEffectSource = Effect::masked(source(h!("behind"))?, source(h!("body"))?).cast()?;
        let wide: IGraphicsEffectSource = Effect::blur(body, RUN * scale).cast()?;
        let full: IGraphicsEffectSource = Effect::solid(wide).cast()?;
        let brush = c.CreateEffectFactory(&Effect::masked(full, source(h!("mask"))?))?.CreateBrush()?;
        brush.SetSourceParameter(h!("behind"), &c.CreateHostBackdropBrush()?)?;
        brush.SetSourceParameter(h!("body"), self.body.brush())?;
        brush.SetSourceParameter(h!("mask"), self.spill.mask.brush())?;
        Ok(brush)
    }
    /// The device was replaced, and the masks are gone with it.
    pub fn stale(&self) -> bool {
        self.line.get().is_some() && self.edge.mask.stale()
    }
    /// How much of it there is, up to 1.
    pub fn show(&self, level: f32, time: Duration) -> Result<()> {
        if self.level.replace(level) == level {
            return Ok(());
        }
        // Without it the compositor has nothing to blur. Once shown it stays, and an opacity of 0 costs nothing.
        if level > 0.0 {
            self.visual.SetIsVisible(true)?;
        }
        fade(&self.visual, None, level, time, Duration::ZERO)
    }
}

/// How much of the spill is seen on the line, and after how much of the strip it has run out. From one half on it gets to
/// the edge of the screen, and beyond that there is more and more left of it there.
fn runs(spill: f32) -> (f32, f32) {
    ((spill * 4.0).min(1.0) * 0.9, 0.3 + 1.4 * spill)
}

/// How much each of `n` rows shows, when the line is `at` that row: `most` on the line, nothing `reach` above it or `rest`
/// below it.
fn veil(n: u32, at: f32, reach: f32, most: f32, rest: f32) -> Vec<f32> {
    let smooth = |t: f32| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    (0..n)
        .map(|y| {
            let d = y as f32 + 0.5 - at;
            most * smooth(1.0 - if d < 0.0 { -d / reach.max(1.0) } else { d / rest.max(1.0) })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_veil_hides_the_line_and_has_no_line_of_its_own() {
        for (n, at, reach) in [(74, 16.0, 16.0), (111, 24.0, 24.0), (148, 32.0, 32.0), (122, 64.0, 64.0), (218, 160.0, 16.0)] {
            let v = veil(n, at, reach, 1.0, (n as f32 - at) * 0.92);
            assert_eq!(v.len(), n as usize);
            // Whole on both sides of the line, gone at both ends.
            assert!(v[at as usize - 1] > 0.98 && v[at as usize] > 0.98, "{n}");
            assert!(v[(at - reach) as usize] < 0.01 && v[n as usize - 1] == 0.0, "{n}");
            assert!(v[..(at - reach) as usize].iter().all(|a| *a == 0.0), "{n}: touches more of the window than it should");
            assert!(v.windows(2).all(|p| (p[0] - p[1]).abs() < 0.1), "{n}: a step");
            assert!(v.iter().all(|a| (0.0..=1.0).contains(a)));
        }
        // Nothing sensible to draw, but no reason to fall over.
        assert_eq!(veil(1, 0.0, 0.0, 1.0, 0.0).len(), 1);
        assert_eq!(veil(4, 9.0, 9.0, 1.0, 0.0).len(), 4);
    }
    #[test]
    fn a_full_spill_reaches_the_edge_of_the_screen() {
        // 170 rows of the window and 58 of the strip.
        let rows = |spill: f32| {
            let (most, rest) = runs(spill);
            veil(228, 170.0, 16.0, most, 58.0 * rest)
        };
        let last = |spill: f32| rows(spill)[227];
        assert!(rows(0.0).iter().all(|a| *a == 0.0), "switched off");
        assert!(last(0.3) == 0.0 && last(0.5) < 0.01);
        assert!(last(1.0) > 0.3, "{}", last(1.0));
        // Further with every step of the slider, everywhere.
        for i in 0..20 {
            let (a, b) = (rows(i as f32 / 20.0), rows((i + 1) as f32 / 20.0));
            assert!(a.iter().zip(&b).all(|(a, b)| a <= b), "{i}");
        }
    }
}
