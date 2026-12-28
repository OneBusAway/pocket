//! The arrivals board for pixel displays: each stop's name in a bar, then its
//! next buses (route, headsign, time), with a footer.
//!
//! The layout draws on any [`embedded_graphics_core`] [`DrawTarget`] whose
//! colour is a [`Role`]: paper, ink or alert. A display maps those to its own
//! colours with [`Mapped`] (an OLED's `BinaryColor::Off` for paper, a TFT's
//! `Rgb565::RED` for alert, ...). [`Panel`] says how big the display is,
//! which font set to use ([`Layout`]), and whether to show clock times or
//! countdowns ([`TimeStyle`]).
//!
//! The reference display is Adafruit's 2.13" HD tricolor FeatherWing
//! (product 4814, SSD1680, 250×122): [`Panel::FEATHERWING_213`], drawn into a
//! [`Frame`] laid out the way its controller takes it. A tricolor panel
//! takes about 15 seconds to refresh and shouldn't refresh more often than
//! every few minutes, so it shows clock times, which stay right between
//! refreshes, rather than countdowns. [`Board`] is what's on the screen
//! apart from the "updated" stamp: redraw when it changes.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::convert::Infallible;

use chrono_tz::Tz;
use embedded_graphics_core::Pixel;
use embedded_graphics_core::draw_target::DrawTarget;
use embedded_graphics_core::geometry::{Dimensions, OriginDimensions, Point, Size};
use embedded_graphics_core::pixelcolor::PixelColor;
use embedded_graphics_core::primitives::Rectangle;
use u8g2_fonts::types::{FontColor, HorizontalAlignment, VerticalPosition};
use u8g2_fonts::{FontRenderer, fonts};

use crate::arrivals::round_minutes;
use crate::display::{Departure, Snapshot};
use crate::text::{Charset, fold, fold_title};
use crate::{ArrivalStatus, Index};

/// The FeatherWing panel's size in pixels, landscape.
pub const WIDTH: u32 = 250;
pub const HEIGHT: u32 = 122;

/// Bytes per gate line in the controller's RAM: 122 source pixels, padded to
/// 128 bits.
const STRIDE: usize = HEIGHT.div_ceil(8) as usize;

/// Bytes in each of the two planes the controller takes.
pub const PLANE_LEN: usize = STRIDE * WIDTH as usize;

/// A buffered arrival this many minutes late or more is drawn as an alert.
pub const LATE_MINUTES: i64 = 2;

/// What a pixel is for. A display maps each role to a colour it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// The background: white on e-ink, off on an OLED.
    Paper,
    /// Text and title bars.
    Ink,
    /// Late, canceled and skipped buses: red on a tricolor panel. A display
    /// with no third colour maps it to ink and sets
    /// [`AlertStyle::Inverse`].
    Alert,
}

impl PixelColor for Role {
    type Raw = ();
}

/// A full screen for the FeatherWing, held as the two planes its SSD1680
/// takes.
///
/// The layout matches Adafruit_EPD's for this panel at rotation 0: each
/// screen column is one 16-byte gate line, rightmost column first, with the
/// top pixel in the most significant bit. The black plane is inverted (a
/// clear bit is black); a set bit in the red plane is red. Paper is white,
/// ink black, alert red.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    black: Vec<u8>,
    red: Vec<u8>,
    flipped: bool,
}

impl Frame {
    /// A white screen. `flipped` turns everything drawn upside down, for a
    /// panel mounted the other way up.
    pub fn new(flipped: bool) -> Frame {
        Frame {
            black: vec![0xFF; PLANE_LEN],
            red: vec![0x00; PLANE_LEN],
            flipped,
        }
    }

    /// The black/white plane, for the controller's RAM 0x24.
    pub fn black_plane(&self) -> &[u8] {
        &self.black
    }

    /// The red plane, for the controller's RAM 0x26.
    pub fn red_plane(&self) -> &[u8] {
        &self.red
    }

    fn locate(&self, x: i32, y: i32) -> Option<(usize, u8)> {
        if !(0..WIDTH as i32).contains(&x) || !(0..HEIGHT as i32).contains(&y) {
            return None;
        }
        let (x, y) = if self.flipped {
            (WIDTH as i32 - 1 - x, HEIGHT as i32 - 1 - y)
        } else {
            (x, y)
        };
        let addr = (WIDTH as usize - 1 - x as usize) * STRIDE + y as usize / 8;
        Some((addr, 0x80 >> (y % 8)))
    }

    pub fn set(&mut self, x: i32, y: i32, role: Role) {
        let Some((addr, bit)) = self.locate(x, y) else {
            return;
        };
        match role {
            Role::Paper => {
                self.black[addr] |= bit;
                self.red[addr] &= !bit;
            }
            Role::Ink => {
                self.black[addr] &= !bit;
                self.red[addr] &= !bit;
            }
            Role::Alert => {
                self.black[addr] |= bit;
                self.red[addr] |= bit;
            }
        }
    }

    /// The role at a pixel; paper off the screen.
    pub fn get(&self, x: i32, y: i32) -> Role {
        match self.locate(x, y) {
            None => Role::Paper,
            Some((addr, bit)) if self.red[addr] & bit != 0 => Role::Alert,
            Some((addr, bit)) if self.black[addr] & bit == 0 => Role::Ink,
            Some(_) => Role::Paper,
        }
    }
}

impl OriginDimensions for Frame {
    fn size(&self) -> Size {
        Size::new(WIDTH, HEIGHT)
    }
}

impl DrawTarget for Frame {
    type Color = Role;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Infallible>
    where
        I: IntoIterator<Item = Pixel<Role>>,
    {
        for Pixel(p, role) in pixels {
            self.set(p.x, p.y, role);
        }
        Ok(())
    }

    fn clear(&mut self, role: Role) -> Result<(), Infallible> {
        let (black, red) = match role {
            Role::Paper => (0xFF, 0x00),
            Role::Ink => (0x00, 0x00),
            Role::Alert => (0xFF, 0xFF),
        };
        self.black.fill(black);
        self.red.fill(red);
        Ok(())
    }
}

/// Draws [`Role`]s on any display, through `map`: wrap a display driver's
/// `DrawTarget` in this to draw the board on it.
///
/// ```ignore
/// // An SSD1306 OLED: lit pixels are ink.
/// let mut target = Mapped::new(&mut oled, |r| match r {
///     Role::Paper => BinaryColor::Off,
///     Role::Ink | Role::Alert => BinaryColor::On,
/// });
/// board.draw_on(&mut target, &panel, Some(now))?;
/// ```
pub struct Mapped<'a, D, F> {
    target: &'a mut D,
    map: F,
}

impl<'a, D, F> Mapped<'a, D, F>
where
    D: DrawTarget,
    F: Fn(Role) -> D::Color,
{
    pub fn new(target: &'a mut D, map: F) -> Self {
        Mapped { target, map }
    }
}

impl<D: core::fmt::Debug, F> core::fmt::Debug for Mapped<'_, D, F> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Mapped")
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

impl<D: Dimensions, F> Dimensions for Mapped<'_, D, F> {
    fn bounding_box(&self) -> Rectangle {
        self.target.bounding_box()
    }
}

impl<D, F> DrawTarget for Mapped<'_, D, F>
where
    D: DrawTarget,
    F: Fn(Role) -> D::Color,
{
    type Color = Role;
    type Error = D::Error;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), D::Error>
    where
        I: IntoIterator<Item = Pixel<Role>>,
    {
        let map = &self.map;
        self.target
            .draw_iter(pixels.into_iter().map(|Pixel(p, r)| Pixel(p, map(r))))
    }

    fn fill_contiguous<I>(&mut self, area: &Rectangle, colors: I) -> Result<(), D::Error>
    where
        I: IntoIterator<Item = Role>,
    {
        let map = &self.map;
        self.target
            .fill_contiguous(area, colors.into_iter().map(map))
    }

    fn fill_solid(&mut self, area: &Rectangle, color: Role) -> Result<(), D::Error> {
        self.target.fill_solid(area, (self.map)(color))
    }

    fn clear(&mut self, color: Role) -> Result<(), D::Error> {
        self.target.clear((self.map)(color))
    }
}

/// How a row shows when its bus comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeStyle {
    /// `2:07`: for a display that refreshes rarely (tricolor e-ink), since a
    /// clock time stays right between refreshes.
    Clock,
    /// `5 min`, `now`: for a display that redraws at least every minute
    /// (OLED, TFT, LCD), like the OneBusAway apps.
    Countdown,
}

/// How an alert (late, canceled, skipped) time stands out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertStyle {
    /// In [`Role::Alert`]: for a display with a third colour.
    Color,
    /// In paper on an ink box: for a display with two colours.
    Inverse,
}

/// Fonts and pixel metrics. [`Layout::DEFAULT`] is the FeatherWing's;
/// [`Layout::SMALL`] fits small displays such as a 128×64 OLED. A display
/// that wants other fonts can fill in its own: each font's baseline sits 3
/// px above the bottom of a title bar and 2 px above the bottom of a row.
///
/// Every font needs its license in NOTICE and both `deny.toml` files.
#[derive(Debug, Clone)]
pub struct Layout {
    /// Left and right margin.
    pub margin: i32,
    /// Space between columns.
    pub gap: i32,
    pub title_h: u32,
    /// Space between a title bar and its first row.
    pub title_gap: u32,
    pub row_h: u32,
    pub footer_h: u32,
    /// The route column's widest.
    pub max_route_w: i32,
    /// Headsigns are left out when there's less room than this for them.
    pub min_headsign_w: i32,
    pub alert: AlertStyle,
    /// What the fonts can draw; text is folded to it.
    pub charset: Charset,
    /// Stop names.
    pub title: FontRenderer,
    /// Routes and real-time times.
    pub bold: FontRenderer,
    /// Headsigns, scheduled times and notes.
    pub regular: FontRenderer,
    /// Stop IDs and the footer.
    pub small: FontRenderer,
}

impl Layout {
    /// The FeatherWing's: X11 Helvetica, 10 px rows of text in 13 px rows.
    pub const DEFAULT: Layout = Layout {
        margin: 2,
        gap: 4,
        title_h: 12,
        title_gap: 2,
        row_h: 13,
        footer_h: 10,
        max_route_w: 64,
        min_headsign_w: 24,
        alert: AlertStyle::Color,
        charset: Charset::Latin1,
        title: FontRenderer::new::<fonts::u8g2_font_helvB08_tf>().with_ignore_unknown_chars(true),
        bold: FontRenderer::new::<fonts::u8g2_font_helvB10_tf>().with_ignore_unknown_chars(true),
        regular: FontRenderer::new::<fonts::u8g2_font_helvR10_tf>().with_ignore_unknown_chars(true),
        small: FontRenderer::new::<fonts::u8g2_font_helvR08_tf>().with_ignore_unknown_chars(true),
    };

    /// For displays under about 100 px tall or 200 px wide: the same
    /// Helvetica at 8 px throughout.
    pub const SMALL: Layout = Layout {
        margin: 1,
        gap: 3,
        title_h: 11,
        title_gap: 1,
        row_h: 10,
        footer_h: 9,
        max_route_w: 32,
        min_headsign_w: 20,
        alert: AlertStyle::Color,
        charset: Charset::Latin1,
        title: FontRenderer::new::<fonts::u8g2_font_helvB08_tf>().with_ignore_unknown_chars(true),
        bold: FontRenderer::new::<fonts::u8g2_font_helvB08_tf>().with_ignore_unknown_chars(true),
        regular: FontRenderer::new::<fonts::u8g2_font_helvR08_tf>().with_ignore_unknown_chars(true),
        small: FontRenderer::new::<fonts::u8g2_font_helvR08_tf>().with_ignore_unknown_chars(true),
    };

    /// The built-in layout that suits a display of `size`.
    pub fn for_size(size: Size) -> Layout {
        if size.height < 100 || size.width < 200 {
            Layout::SMALL
        } else {
            Layout::DEFAULT
        }
    }
}

/// A display, as the board sees it.
#[derive(Debug, Clone)]
pub struct Panel {
    pub size: Size,
    pub layout: Layout,
    pub time: TimeStyle,
}

impl Panel {
    /// Adafruit's 2.13" tricolor FeatherWing: 250×122, clock times.
    pub const FEATHERWING_213: Panel = Panel {
        size: Size::new(WIDTH, HEIGHT),
        layout: Layout::DEFAULT,
        time: TimeStyle::Clock,
    };

    /// A display of `size` with the built-in layout that suits it.
    pub fn new(size: Size, time: TimeStyle) -> Panel {
        Panel {
            size,
            layout: Layout::for_size(size),
            time,
        }
    }

    /// Lines (arrivals or "no buses" notes) that fit under `stops` titles.
    /// 0 when the titles alone fill the screen.
    pub fn rows_that_fit(&self, stops: usize) -> usize {
        let l = &self.layout;
        let titles =
            (l.title_h + l.title_gap).saturating_mul(u32::try_from(stops).unwrap_or(u32::MAX));
        let body = self
            .size
            .height
            .saturating_sub(l.footer_h)
            .saturating_sub(titles);
        (body / l.row_h.max(1)) as usize
    }
}

/// What the screen shows, apart from the "updated" stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Board {
    pub sections: Vec<Section>,
    /// The agency's timezone, for the clock times.
    pub tz: Tz,
}

/// One stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    /// Shown at the right of the title: stops on either side of a street
    /// often share a name.
    pub stop_id: String,
    pub rows: Vec<Row>,
    /// Shown instead of rows when there are none, if there's room for it.
    pub empty: Option<String>,
}

/// One arrival.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub route: String,
    pub headsign: String,
    /// `2:07`, `~2:07` (headway estimate), `5 min`, `now`, `canceled` or
    /// `skipped`.
    pub time: String,
    /// Late, canceled or skipped.
    pub alert: bool,
    /// From real-time data (drawn bold) rather than the schedule.
    pub live: bool,
}

/// `2:07` in the agency timezone; the panel has no room for AM/PM, and the
/// window is under an hour.
fn short_clock(t: i64, tz: Tz) -> String {
    crate::render::format_time(t, tz, "%-I:%M")
}

fn row(d: &impl Departure, now: i64, tz: Tz, style: TimeStyle, charset: Charset) -> Row {
    let (time, alert) = match d.status() {
        ArrivalStatus::Canceled => ("canceled".into(), true),
        ArrivalStatus::Skipped => ("skipped".into(), true),
        ArrivalStatus::Scheduled => {
            let when = match style {
                TimeStyle::Clock => short_clock(d.at(), tz),
                // Never negative: departed buses are dropped.
                TimeStyle::Countdown => crate::render::minutes(d.minutes_away(now).max(0)),
            };
            let late = d
                .deviation_secs()
                .is_some_and(|s| round_minutes(s) >= LATE_MINUTES);
            let time = if d.is_estimate() {
                alloc::format!("~{when}")
            } else {
                when
            };
            (time, late)
        }
    };
    Row {
        route: fold(d.route(), charset),
        headsign: fold(d.headsign(), charset),
        time,
        alert,
        live: d.is_live(),
    }
}

impl Board {
    /// The board for `index`'s stops, given their arrivals as
    /// [`arrivals::for_stops`](crate::arrivals::for_stops) returns them.
    pub fn for_index<D: Departure>(
        index: &Index,
        per_stop: &[Vec<D>],
        now: i64,
        minutes_after: u32,
        panel: &Panel,
    ) -> Board {
        let stops: Vec<_> = index
            .stops
            .iter()
            .zip(per_stop)
            .map(|(s, list)| (s.name.as_str(), s.id.as_str(), list.as_slice()))
            .collect();
        Board::new(&stops, now, index.timezone, minutes_after, panel)
    }

    /// Each of `index`'s stops with `note` in place of arrivals: for a
    /// display to show at boot, before there's data (or a clock), instead of
    /// what it kept from before power-off. Draw it with no "updated" time.
    pub fn waiting(index: &Index, note: &str, panel: &Panel) -> Board {
        let charset = panel.layout.charset;
        let note = fold(note, charset);
        let sections = index
            .stops
            .iter()
            .map(|s| Section {
                title: fold_title(&s.name, &s.id, charset),
                stop_id: fold(&s.id, charset),
                rows: Vec::new(),
                empty: Some(note.clone()),
            })
            .collect();
        Board {
            sections,
            tz: index.timezone,
        }
    }

    /// The board for a [`Snapshot`] at `now`: for a display that keeps the
    /// poll's buses and redraws between polls.
    pub fn for_snapshot(snapshot: &Snapshot, now: i64, panel: &Panel) -> Board {
        let buses: Vec<Vec<_>> = snapshot.stops.iter().map(|s| s.buses().collect()).collect();
        let stops: Vec<_> = snapshot
            .stops
            .iter()
            .zip(&buses)
            .map(|(s, list)| (s.title.as_str(), s.stop_id.as_str(), list.as_slice()))
            .collect();
        Board::new(
            &stops,
            now,
            snapshot.tz,
            snapshot.remaining_minutes(now),
            panel,
        )
    }

    /// The board for `stops` (name, ID and buses, soonest first) at `now`.
    /// Buses that have already left are dropped: a clock time already past
    /// is no use on a screen that refreshes every few minutes. A countdown
    /// keeps a bus at `now` until it's a rounded minute gone, as the LCD and
    /// a [`Snapshot`] do. The rows that fit on `panel` are shared out among
    /// the stops in turn. Text is folded to the layout's charset.
    pub fn new<D: Departure>(
        stops: &[(&str, &str, &[D])],
        now: i64,
        tz: Tz,
        minutes_after: u32,
        panel: &Panel,
    ) -> Board {
        let upcoming: Vec<Vec<&D>> = stops
            .iter()
            .map(|(_, _, list)| {
                list.iter()
                    .filter(|d| match panel.time {
                        TimeStyle::Clock => d.at() >= now,
                        TimeStyle::Countdown => d.minutes_away(now) >= 0,
                    })
                    .collect()
            })
            .collect();
        let mut take = vec![0usize; stops.len()];
        // A stop with nothing coming takes a line to say so, in its turn,
        // when there's room for it.
        let mut note = vec![false; stops.len()];
        let mut left = panel.rows_that_fit(stops.len());
        let longest = upcoming.iter().map(Vec::len).max().unwrap_or(0).max(1);
        for round in 0..longest {
            for ((n, noted), list) in take.iter_mut().zip(&mut note).zip(&upcoming) {
                if left == 0 {
                    break;
                }
                if round < list.len() {
                    *n += 1;
                    left -= 1;
                } else if round == 0 {
                    *noted = true;
                    left -= 1;
                }
            }
        }
        let sections = stops
            .iter()
            .zip(&upcoming)
            .zip(take.iter().zip(&note))
            .map(|(((name, id, _), list), (&n, &noted))| Section {
                title: fold_title(name, id, panel.layout.charset),
                stop_id: fold(id, panel.layout.charset),
                rows: list
                    .iter()
                    .take(n)
                    .map(|d| row(*d, now, tz, panel.time, panel.layout.charset))
                    .collect(),
                empty: noted.then(|| alloc::format!("No buses in the next {minutes_after} min")),
            })
            .collect();
        Board { sections, tz }
    }

    /// Draws the board on the FeatherWing, with "updated" and the time
    /// `updated` (if any) at the bottom.
    pub fn draw(&self, updated: Option<i64>, flipped: bool) -> Frame {
        let mut f = Frame::new(flipped);
        let Ok(()) = self.draw_on(&mut f, &Panel::FEATHERWING_213, updated);
        f
    }

    /// Draws the board on `target`, a display of `panel`'s size, with
    /// "updated" and the time `updated` (if any) at the bottom. Clears it
    /// first.
    pub fn draw_on<D>(
        &self,
        target: &mut D,
        panel: &Panel,
        updated: Option<i64>,
    ) -> Result<(), D::Error>
    where
        D: DrawTarget<Color = Role>,
    {
        let l = &panel.layout;
        let (w, h) = (panel.size.width, panel.size.height);
        target.clear(Role::Paper)?;
        let mut pen = Pen { target };
        let right = w as i32 - l.margin;
        let route_w = self
            .sections
            .iter()
            .flat_map(|s| &s.rows)
            .map(|r| width(&l.bold, &r.route))
            .max()
            .unwrap_or(0)
            .min(l.max_route_w);

        // Board::new only hands out the lines that fit, but titles alone can
        // overflow; keep them off the footer.
        let body_bottom = h.saturating_sub(l.footer_h) as i32;
        let row_h = l.row_h as i32;
        let mut y = 0i32;
        for section in &self.sections {
            if y + l.title_h as i32 > body_bottom {
                break;
            }
            pen.fill(0, y, w, l.title_h, Role::Ink)?;
            let title_y = y + l.title_h as i32 - 3;
            pen.text(
                &l.small,
                &section.stop_id,
                right,
                title_y,
                Role::Paper,
                true,
            )?;
            let id_w = width(&l.small, &section.stop_id);
            let name = fit(&l.title, &section.title, right - id_w - l.gap - l.margin);
            pen.text(&l.title, &name, l.margin, title_y, Role::Paper, false)?;
            y += (l.title_h + l.title_gap) as i32;

            let baseline = |y: i32| y + row_h - 2;
            if let Some(note) = &section.empty {
                if y + row_h > body_bottom {
                    continue;
                }
                let note = fit(&l.regular, note, right - l.margin);
                pen.text(&l.regular, &note, l.margin, baseline(y), Role::Ink, false)?;
                y += row_h;
            }
            for r in &section.rows {
                if y + row_h > body_bottom {
                    break;
                }
                let time_font = if r.live { &l.bold } else { &l.regular };
                let time_w = width(time_font, &r.time);
                let pad = 2;
                let box_pad = if r.alert && l.alert == AlertStyle::Inverse {
                    pad
                } else {
                    0
                };
                // On a narrow display the time (and its alert box) keeps
                // its room; the route is cut rather than drawn under it.
                let route_room = route_w.min(right - time_w - box_pad - l.gap - l.margin);
                let route = fit(&l.bold, &r.route, route_room);
                pen.text(&l.bold, &route, l.margin, baseline(y), Role::Ink, false)?;
                let head_x = l.margin + route_w + l.gap;
                // Clear of the time's alert box, too, whatever the gap.
                let head_w = right - time_w - l.gap.max(box_pad) - head_x;
                if head_w >= l.min_headsign_w {
                    let head = fit(&l.regular, &r.headsign, head_w);
                    pen.text(&l.regular, &head, head_x, baseline(y), Role::Ink, false)?;
                }
                let ink = match (r.alert, l.alert) {
                    (false, _) => Role::Ink,
                    (true, AlertStyle::Color) => Role::Alert,
                    (true, AlertStyle::Inverse) => {
                        let box_w = (time_w + 2 * pad).max(0) as u32;
                        let box_h = l.row_h.saturating_sub(1);
                        pen.fill(right + pad - box_w as i32, y, box_w, box_h, Role::Ink)?;
                        Role::Paper
                    }
                };
                pen.text(time_font, &r.time, right, baseline(y), ink, true)?;
                y += row_h;
            }
        }

        let footer_y = h as i32 - 2;
        let stamp = updated
            .map(|t| alloc::format!("updated {}", crate::render::clock(t, self.tz)))
            .unwrap_or_default();
        let brand = "OneBusAway Pocket";
        if width(&l.small, brand) + l.gap + width(&l.small, &stamp) <= right - l.margin {
            pen.text(&l.small, brand, l.margin, footer_y, Role::Ink, false)?;
        }
        pen.text(&l.small, &stamp, right, footer_y, Role::Ink, true)?;
        Ok(())
    }
}

/// Draws on a target, passing on only the target's own errors.
struct Pen<'a, D> {
    target: &'a mut D,
}

impl<D: DrawTarget<Color = Role>> Pen<'_, D> {
    fn fill(&mut self, x: i32, y: i32, w: u32, h: u32, role: Role) -> Result<(), D::Error> {
        let area = Rectangle::new(Point::new(x, y), Size::new(w, h));
        self.target.fill_solid(&area, role)
    }

    /// Draws `s` on the baseline at `y`, starting at `x` or, if `right`,
    /// ending there.
    fn text(
        &mut self,
        font: &FontRenderer,
        s: &str,
        x: i32,
        y: i32,
        role: Role,
        right: bool,
    ) -> Result<(), D::Error> {
        let (at, color) = (Point::new(x, y), FontColor::Transparent(role));
        let base = VerticalPosition::Baseline;
        let drawn = if right {
            font.render_aligned(s, at, base, HorizontalAlignment::Right, color, self.target)
                .map(drop)
        } else {
            font.render(s, at, base, color, self.target).map(drop)
        };
        // An unknown glyph is skipped, and a transparent background is
        // always supported: only the display can fail.
        match drawn {
            Err(u8g2_fonts::Error::DisplayError(e)) => Err(e),
            _ => Ok(()),
        }
    }
}

/// How far `s` advances the pen.
fn width(font: &FontRenderer, s: &str) -> i32 {
    font.get_rendered_dimensions(s, Point::zero(), VerticalPosition::Top)
        .map_or(0, |d| d.advance.x)
}

/// The longest prefix of `s` that fits in `max` pixels.
fn fit(font: &FontRenderer, s: &str, max: i32) -> String {
    let fits = |t: &str| width(font, t) <= max;
    if fits(s) {
        return s.into();
    }
    let mut end = s.len();
    while end > 0 {
        end = s[..end].char_indices().last().map_or(0, |(i, _)| i);
        let t = s[..end].trim_end();
        if fits(t) {
            return t.into();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::StopSnapshot;
    use crate::{Arrival, ArrivalFrequency};
    use chrono_tz::America::Los_Angeles;

    /// 2026-11-30 14:00 PST.
    const NOW: i64 = 1_796_076_000;

    const WING: &Panel = &Panel::FEATHERWING_213;

    fn arrival<'a>(route: &'a str, headsign: &'a str, min: i64, dev: Option<i64>) -> Arrival<'a> {
        let mut a = crate::testutil::departure(route, headsign, NOW, min);
        a.predicted_arrival = dev.map(|d| a.scheduled_arrival + d);
        a.predicted_departure = a.predicted_arrival;
        a
    }

    fn board(stops: &[(&str, &str, &[Arrival<'_>])]) -> Board {
        Board::new(stops, NOW, Los_Angeles, 35, WING)
    }

    /// A display of any size, one role per pixel.
    struct Canvas {
        size: Size,
        px: Vec<Role>,
    }

    impl Canvas {
        fn new(w: u32, h: u32) -> Canvas {
            Canvas {
                size: Size::new(w, h),
                px: vec![Role::Ink; (w * h) as usize],
            }
        }

        fn get(&self, x: i32, y: i32) -> Role {
            self.px[(y * self.size.width as i32 + x) as usize]
        }
    }

    impl OriginDimensions for Canvas {
        fn size(&self) -> Size {
            self.size
        }
    }

    impl DrawTarget for Canvas {
        type Color = Role;
        type Error = Infallible;
        fn draw_iter<I: IntoIterator<Item = Pixel<Role>>>(
            &mut self,
            pixels: I,
        ) -> Result<(), Infallible> {
            let (w, h) = (self.size.width as i32, self.size.height as i32);
            for Pixel(p, r) in pixels {
                if (0..w).contains(&p.x) && (0..h).contains(&p.y) {
                    self.px[(p.y * w + p.x) as usize] = r;
                }
            }
            Ok(())
        }
    }

    /// The frame as text, one character per pixel: `.` paper, `#` ink,
    /// `r` alert.
    fn ascii(w: u32, h: u32, get: impl Fn(i32, i32) -> Role) -> String {
        let mut out = String::new();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                out.push(match get(x, y) {
                    Role::Paper => '.',
                    Role::Ink => '#',
                    Role::Alert => 'r',
                });
            }
            out.push('\n');
        }
        out
    }

    /// Compares `got` with `tests/golden/<name>.txt`. `UPDATE_GOLDEN=1`
    /// rewrites the file; a mismatch writes `<name>.actual.txt` beside it.
    fn golden(name: &str, got: &str) {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
        let path = dir.join(alloc::format!("{name}.txt"));
        if std::env::var("UPDATE_GOLDEN").is_ok_and(|v| v == "1") {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, got).unwrap();
            return;
        }
        let want = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e}; run with UPDATE_GOLDEN=1", path.display()));
        if got != want {
            let actual = dir.join(alloc::format!("{name}.actual.txt"));
            std::fs::write(&actual, got).unwrap();
            panic!(
                "{name} differs from {}; see {}",
                path.display(),
                actual.display()
            );
        }
    }

    fn golden_frame(name: &str, f: &Frame) {
        golden(name, &ascii(WIDTH, HEIGHT, |x, y| f.get(x, y)));
    }

    /// Two stops' buses with every kind of row; the second stop's are given.
    fn mixed<'a>(two: &'a [Arrival<'a>]) -> [(&'static str, &'static str, Vec<Arrival<'a>>); 3] {
        let mut c = arrival("40", "Northgate", 9, None);
        c.status = ArrivalStatus::Canceled;
        let mut h = arrival("C Line", "Westwood Village", 12, None);
        h.frequency = Some(ArrivalFrequency {
            headway_secs: 600,
            exact_times: false,
            start_secs: 0,
        });
        let one = vec![
            arrival(
                "C Line",
                "Downtown Seattle via Alaska Junction",
                3,
                Some(30),
            ),
            arrival("C Line", "Downtown Seattle", 8, Some(240)),
            c,
            h,
        ];
        [
            ("Alaska Junction & California Ave SW", "1000", one),
            ("SLU (NB)", "2", two.to_vec()),
            ("Empty", "3", Vec::new()),
        ]
    }

    fn as_stops<'a, 'b>(
        m: &'b [(&'static str, &'static str, Vec<Arrival<'a>>)],
    ) -> Vec<(&'static str, &'static str, &'b [Arrival<'a>])> {
        m.iter().map(|(n, i, l)| (*n, *i, l.as_slice())).collect()
    }

    #[test]
    fn matches_the_golden_boards() {
        let two = [arrival("RapidRide H", "Burien Transit Center", 6, None)];
        let m = mixed(&two);
        let b = board(&as_stops(&m));
        golden_frame("screen_mixed", &b.draw(Some(NOW + 60), false));
        golden_frame("screen_mixed_flipped", &b.draw(Some(NOW + 60), true));

        // One stop, one route: every line goes to it.
        let many: Vec<_> = (0..9)
            .map(|i| arrival("7", "Rainier Beach", i * 4 + 1, Some(20)))
            .collect();
        let b = board(&[("3rd Ave & Pike St", "431", &many)]);
        golden_frame("screen_one_route", &b.draw(Some(NOW), false));

        // More titles than fit.
        let a = [arrival("7", "x", 3, None)];
        let stops: Vec<(&str, &str, &[Arrival<'_>])> =
            (0..12).map(|_| ("Stop", "1", &a[..])).collect();
        golden_frame("screen_overflow", &board(&stops).draw(Some(NOW), false));
    }

    #[test]
    fn a_waiting_board_lists_the_stops_with_a_note_and_no_stamp() {
        // At boot, before Wi-Fi and the clock: replaces whatever the panel
        // kept from before power-off, which could pass for real times.
        let index = crate::build_index(
            &mut crate::testutil::feed(),
            &[
                crate::testutil::stop("S1", &[]),
                crate::testutil::stop("S2", &[]),
            ],
        )
        .unwrap();
        let b = Board::waiting(
            &index,
            "Waiting for real-time data",
            &Panel::FEATHERWING_213,
        );
        assert_eq!(b.sections.len(), 2);
        for (section, stop) in b.sections.iter().zip(&index.stops) {
            assert_eq!(section.stop_id, stop.id);
            assert!(section.rows.is_empty());
            assert_eq!(section.empty.as_deref(), Some("Waiting for real-time data"));
        }
        // No "updated" time: the clock isn't set yet.
        golden_frame("screen_waiting", &b.draw(None, false));
    }

    #[test]
    fn matches_the_golden_boards_on_other_displays() {
        let two = [arrival("RapidRide H", "Burien Transit Center", 6, None)];
        let m = mixed(&two);
        let stops = as_stops(&m);
        let cases = [
            (
                "screen_128x64_mono",
                Size::new(128, 64),
                AlertStyle::Inverse,
            ),
            ("screen_296x128", Size::new(296, 128), AlertStyle::Color),
            (
                "screen_400x300_mono",
                Size::new(400, 300),
                AlertStyle::Inverse,
            ),
        ];
        for (name, size, alert) in cases {
            let mut panel = Panel::new(size, TimeStyle::Countdown);
            panel.layout.alert = alert;
            let b = Board::new(&stops, NOW, Los_Angeles, 35, &panel);
            let mut c = Canvas::new(size.width, size.height);
            let Ok(()) = b.draw_on(&mut c, &panel, Some(NOW));
            golden(name, &ascii(size.width, size.height, |x, y| c.get(x, y)));
        }
    }

    #[test]
    fn pixels_land_where_adafruit_puts_them() {
        let mut f = Frame::new(false);
        // Top-left pixel: the last gate line, first byte, top bit.
        f.set(0, 0, Role::Ink);
        assert_eq!(f.black_plane()[249 * STRIDE], 0x7F);
        // Bottom-right: the first gate line, byte 15, bit 1 (y = 121).
        f.set(249, 121, Role::Alert);
        assert_eq!(f.red_plane()[15], 0x40);
        assert_eq!(
            f.black_plane()[15],
            0xFF,
            "red leaves the black plane white"
        );
        assert_eq!(
            (f.get(0, 0), f.get(249, 121), f.get(5, 5)),
            (Role::Ink, Role::Alert, Role::Paper)
        );
        f.set(0, 0, Role::Paper);
        assert_eq!(f.black_plane()[249 * STRIDE], 0xFF);
    }

    #[test]
    fn flipping_turns_the_screen_upside_down() {
        let mut f = Frame::new(true);
        f.set(0, 0, Role::Ink);
        assert_eq!(f.black_plane()[15], 0xBF);
        assert_eq!(f.get(0, 0), Role::Ink);
    }

    #[test]
    fn rows_show_clock_times_and_mark_late_and_canceled() {
        let r = |a: &Arrival<'_>| row(a, NOW, Los_Angeles, TimeStyle::Clock, Charset::Latin1);
        let on_time = r(&arrival("7", "Rainier Beach", 5, Some(30)));
        assert_eq!(
            (on_time.time.as_str(), on_time.alert, on_time.live),
            ("2:05", false, true)
        );
        let late = r(&arrival("7", "x", 5, Some(180)));
        assert_eq!((late.time.as_str(), late.alert), ("2:08", true));
        let scheduled = r(&arrival("7", "x", 5, None));
        assert_eq!((scheduled.alert, scheduled.live), (false, false));
        let mut c = arrival("7", "x", 5, None);
        c.status = ArrivalStatus::Canceled;
        assert_eq!(r(&c).time, "canceled");
        let mut h = arrival("7", "x", 5, None);
        h.frequency = Some(ArrivalFrequency {
            headway_secs: 600,
            exact_times: false,
            start_secs: 0,
        });
        assert_eq!(r(&h).time, "~2:05");
    }

    #[test]
    fn rows_can_count_down() {
        let r =
            |a: &Arrival<'_>, now| row(a, now, Los_Angeles, TimeStyle::Countdown, Charset::Latin1);
        let a = arrival("7", "x", 5, Some(180));
        assert_eq!(r(&a, NOW).time, "8 min");
        assert_eq!(r(&a, NOW + 8 * 60 + 20).time, "now");
    }

    #[test]
    fn a_snapshot_board_counts_down_between_polls() {
        let list = [
            arrival("7", "Rainier Beach", 4, None),
            arrival("7", "Rainier Beach", 15, None),
        ];
        let snap = crate::testutil::snapshot(vec![StopSnapshot::new("Pike", "1", &list, NOW, 8)]);
        let panel = Panel::new(Size::new(128, 64), TimeStyle::Countdown);
        let times = |now| -> Vec<String> {
            Board::for_snapshot(&snap, now, &panel).sections[0]
                .rows
                .iter()
                .map(|r| r.time.clone())
                .collect()
        };
        assert_eq!(times(NOW), ["4 min", "15 min"]);
        // Five minutes on, the first bus has gone.
        assert_eq!(times(NOW + 300), ["10 min"]);
    }

    #[test]
    fn a_snapshot_empty_note_counts_down_between_polls() {
        let snap = crate::testutil::snapshot(vec![StopSnapshot::new(
            "Pike",
            "1",
            &[] as &[Arrival<'_>],
            NOW,
            8,
        )]);
        let panel = Panel::new(Size::new(128, 64), TimeStyle::Countdown);
        assert_eq!(
            Board::for_snapshot(&snap, NOW, &panel).sections[0]
                .empty
                .as_deref(),
            Some("No buses in the next 35 min")
        );
        assert_eq!(
            Board::for_snapshot(&snap, NOW + 600, &panel).sections[0]
                .empty
                .as_deref(),
            Some("No buses in the next 25 min")
        );
        assert_eq!(
            Board::for_snapshot(&snap, NOW + 3 * 3600, &panel).sections[0]
                .empty
                .as_deref(),
            Some("No buses in the next 0 min")
        );
    }

    #[test]
    fn shares_rows_among_stops_and_drops_departed_buses() {
        let a: Vec<_> = (0..8).map(|i| arrival("A", "x", i * 4 - 2, None)).collect();
        let b = [arrival("B", "y", 3, None)];
        let board = board(&[("One", "1", &a), ("Two", "2", &b), ("Three", "3", &[])]);
        // Three titles leave 5 lines; Three's note takes one, Two needs one.
        assert_eq!(WING.rows_that_fit(3), 5);
        let counts: Vec<_> = board.sections.iter().map(|s| s.rows.len()).collect();
        assert_eq!(counts, [3, 1, 0]);
        // The bus that left two minutes ago is gone.
        assert_eq!(board.sections[0].rows[0].time, "2:02");
        assert!(board.sections[2].empty.is_some());
    }

    #[test]
    fn more_stops_than_fit_dont_overflow() {
        assert_eq!(WING.rows_that_fit(8), 0);
        assert_eq!(WING.rows_that_fit(20), 0);
        let stops: Vec<(&str, &str, &[Arrival<'_>])> = vec![("S", "1", &[]); 12];
        let board = board(&stops);
        assert!(board.sections.iter().all(|s| s.rows.is_empty()));
        board.draw(Some(NOW), false);
    }

    #[test]
    fn notes_take_turns_with_rows_and_stay_off_the_footer() {
        let a = [arrival("A", "x", 3, None)];
        let none: &[Arrival<'_>] = &[];
        // Six titles leave two lines, for the first two stops.
        let stops = [
            ("S1", "1", none),
            ("S2", "2", &a[..]),
            ("S3", "3", none),
            ("S4", "4", &a[..]),
            ("S5", "5", none),
            ("S6", "6", &a[..]),
        ];
        let b = board(&stops);
        let lines: usize = b
            .sections
            .iter()
            .map(|s| s.rows.len() + usize::from(s.empty.is_some()))
            .sum();
        assert_eq!(lines, WING.rows_that_fit(6));
        assert!(b.sections[0].empty.is_some() && b.sections[1].rows.len() == 1);
        // Nothing but the footer text below the body.
        let f = board(&[("S", "1", none); 12]).draw(Some(NOW), false);
        let body = (HEIGHT - Layout::DEFAULT.footer_h) as i32;
        assert!((body..HEIGHT as i32).all(|y| f.get(WIDTH as i32 / 2, y) == Role::Paper));
    }

    #[test]
    fn any_size_stays_inside_its_body_and_footer() {
        let many: Vec<_> = (0..20)
            .map(|i| {
                arrival(
                    "C Line",
                    "Downtown Seattle via Alaska Junction",
                    i * 2 + 1,
                    Some(200),
                )
            })
            .collect();
        let stops = [
            ("Alaska Junction & California Ave SW", "1000", &many[..]),
            ("Two", "2", &many[..]),
        ];
        for (w, h) in [
            (64, 32),
            (128, 32),
            (128, 64),
            (160, 80),
            (200, 200),
            (250, 122),
            (320, 240),
            (800, 480),
        ] {
            let panel = Panel::new(Size::new(w, h), TimeStyle::Countdown);
            let b = Board::new(&stops, NOW, Los_Angeles, 35, &panel);
            let mut c = Canvas::new(w, h);
            let Ok(()) = b.draw_on(&mut c, &panel, Some(NOW));
            let shown: usize = b.sections.iter().map(|s| s.rows.len()).sum();
            assert_eq!(shown, panel.rows_that_fit(2).min(40), "{w}x{h}");
            // Below the body there's only the footer: the same pixels as a
            // board with no stops.
            let mut footer = Canvas::new(w, h);
            let empty = Board {
                sections: Vec::new(),
                tz: Los_Angeles,
            };
            let Ok(()) = empty.draw_on(&mut footer, &panel, Some(NOW));
            let body = (h - panel.layout.footer_h) as i32;
            let below = |c: &Canvas| {
                ascii(
                    w,
                    h,
                    |x, y| if y >= body { c.get(x, y) } else { Role::Paper },
                )
            };
            assert_eq!(
                below(&c),
                below(&footer),
                "{w}x{h}: drawing over the footer"
            );
        }
    }

    #[test]
    fn a_narrow_display_cuts_the_route_rather_than_drawing_under_the_time() {
        let mut panel = Panel::new(Size::new(64, 32), TimeStyle::Countdown);
        panel.layout.alert = AlertStyle::Inverse;
        let draw = |route: &str| {
            let a = [arrival(route, "x", 10, Some(200))];
            let b = Board::new(&[("S", "1", &a[..])], NOW, Los_Angeles, 35, &panel);
            let mut c = Canvas::new(64, 32);
            let Ok(()) = b.draw_on(&mut c, &panel, Some(NOW));
            c
        };
        let (long, short) = (draw("C Line 1111"), draw("7"));
        // The late time's box, the gap before it, and everything right of
        // it are the same whatever the route.
        let row = (Layout::SMALL.title_h + Layout::SMALL.title_gap) as i32;
        let time_w = width(&Layout::SMALL.regular, "13 min");
        let box_x = 64 - Layout::SMALL.margin - time_w - 2;
        for y in row..row + Layout::SMALL.row_h as i32 {
            for x in box_x - Layout::SMALL.gap..64 {
                assert_eq!(long.get(x, y), short.get(x, y), "({x}, {y})");
            }
        }
    }

    #[test]
    fn mapped_draws_through_to_another_colour() {
        let mut c = Canvas::new(4, 1);
        let mut m = Mapped::new(&mut c, |r| match r {
            Role::Alert => Role::Ink,
            r => r,
        });
        let Ok(()) = m.clear(Role::Paper);
        let Ok(()) = m.draw_iter([Pixel(Point::new(1, 0), Role::Alert)]);
        assert_eq!(m.bounding_box().size, Size::new(4, 1));
        assert_eq!((c.get(0, 0), c.get(1, 0)), (Role::Paper, Role::Ink));
    }

    #[test]
    fn folds_text_the_fonts_lack() {
        let a = [arrival("C Line", "Downtown \u{2013} Westlake", 5, None)];
        let b = board(&[
            ("Côte\u{2011}Saint\u{2011}Luc", "1", &a),
            ("新宿駅", "S12", &[]),
        ]);
        assert_eq!(b.sections[0].title, "Côte-Saint-Luc");
        assert_eq!(b.sections[0].rows[0].headsign, "Downtown - Westlake");
        assert_eq!(b.sections[1].title, "Stop S12");
    }

    #[test]
    fn fits_text_to_a_width() {
        let f = &Layout::DEFAULT.regular;
        let s = "Downtown Seattle via Rainier Ave S";
        let cut = fit(f, s, 80);
        assert!(s.starts_with(&cut) && cut.len() < s.len() && !cut.is_empty());
        assert_eq!(fit(f, "Short", 200), "Short");
    }

    #[test]
    fn draws_titles_and_late_times() {
        let a = [arrival("7", "Rainier Beach", 5, Some(240))];
        let f = board(&[("Pine St & 4th Ave", "1000", &a)]).draw(Some(NOW), false);
        // The title bar is black, and the late time put red at the right.
        assert_eq!(f.get(WIDTH as i32 - 1, 1), Role::Ink);
        let red = (200..WIDTH as i32).any(|x| (12..25).any(|y| f.get(x, y) == Role::Alert));
        assert!(red);
    }
}
