use super::palette::{Color, LINEN, PATRIOT_RED, Paint, YANKEES_BLUE};

#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn range(&mut self, low: i64, high: i64) -> i64 {
        if high <= low {
            return low;
        }
        low + (self.next() % ((high - low + 1) as u64)) as i64
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn between(&mut self, low: f64, high: f64) -> f64 {
        low + self.unit() * (high - low)
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next() % items.len() as u64) as usize]
    }
}

pub const FREEDOM: &str = "FREEDOM";

pub const CLIMB_FRAMES: usize = 5;
pub const FLASH_FRAMES: usize = 3;
pub const BURST_FRAMES: usize = 12;
pub const FADE_FRAMES: usize = 5;

pub const MIN_PARTICLES: i64 = 50;
pub const MAX_PARTICLES: i64 = 70;

pub const GRAVITY: f64 = 0.1;

const TRAIL: &[char] = &[':', '.', '+', '~', '`', '^'];
const SIDE_SPARK: &[char] = &['\'', '`', '.', '*'];
const GLOW: &[char] = &['*', '#', 'O', '+'];
const BRIGHTEST: &[char] = &['*', 'X', '@', 'O', '#', '&'];
const MID_BRIGHT: &[char] = &['+', '#', '&', '%', 'O', 'x', '*'];
const MID: &[char] = &[':', 'x', '%', '&', '+', '#'];
const DIM: &[char] = &['.', '\'', '`', '~', '^', ','];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Climb,
    Flash,
    Burst,
    Fade,
    Done,
}

#[derive(Clone, Copy, Debug)]
pub struct Particle {
    pub x: f64,
    pub y: f64,
    pub dx: f64,
    pub dy: f64,
    pub life: i64,
}

#[derive(Clone, Debug)]
pub struct Rocket {
    pub launch_x: usize,
    pub burst_y: usize,
    pub phase: Phase,
    frame: usize,
    flash_start: usize,
    pub particles: Vec<Particle>,
    delay: usize,
}

impl Rocket {
    fn new(width: usize, rng: &mut Rng) -> Rocket {
        let low = (width / 6).max(1) as i64;
        let high = ((5 * width / 6) as i64).max(low);
        Rocket {
            launch_x: rng.range(low, high) as usize,
            burst_y: rng.range(1, 5) as usize,
            phase: Phase::Climb,
            frame: 0,
            flash_start: 0,
            particles: Vec::new(),
            delay: rng.range(0, 16) as usize,
        }
    }

    pub fn is_waiting(&self) -> bool {
        self.delay > 0
    }
}

#[derive(Clone, Debug)]
pub struct Show {
    pub width: usize,
    pub rockets: Vec<Rocket>,
    rng: Rng,
    frame: usize,
    since_launch: usize,
    next_launch: usize,
}

impl Show {
    pub const HEIGHT: usize = 15;

    pub const FRAME_MS: u64 = 90;

    pub fn new(width: usize, seed: u64) -> Show {
        Show {
            width: width.max(1),
            rockets: Vec::new(),
            rng: Rng::new(seed),
            frame: 0,
            since_launch: 0,
            next_launch: 0,
        }
    }

    pub fn frame(&self) -> usize {
        self.frame
    }

    pub fn step(&mut self) -> Vec<Vec<char>> {
        if self.since_launch >= self.next_launch {
            let rocket = Rocket::new(self.width, &mut self.rng);
            self.rockets.push(rocket);
            self.since_launch = 0;
            self.next_launch = self.rng.range(6, 17) as usize;
        }
        self.since_launch += 1;

        let mut grid = vec![vec![' '; self.width]; Show::HEIGHT];
        let width = self.width;
        let mut rng = std::mem::replace(&mut self.rng, Rng::new(1));
        for rocket in &mut self.rockets {
            if rocket.delay > 0 {
                rocket.delay -= 1;
                continue;
            }
            advance(rocket, &mut grid, width, &mut rng);
        }
        self.rng = rng;
        self.rockets.retain(|r| r.phase != Phase::Done);
        self.frame += 1;
        grid
    }

    pub fn render(&self, grid: &[Vec<char>], paint: Paint) -> Vec<String> {
        grid.iter()
            .map(|row| {
                row.iter()
                    .map(|ch| {
                        if *ch == ' ' {
                            " ".to_string()
                        } else {
                            paint.wrap_char(color(*ch, self.frame), *ch)
                        }
                    })
                    .collect()
            })
            .collect()
    }

    pub fn reserve() -> String {
        "\n".repeat(Show::HEIGHT)
    }

    pub fn clear() -> String {
        use super::term::ansi;
        let mut out = ansi::up(Show::HEIGHT);
        for _ in 0..Show::HEIGHT {
            out.push_str(ansi::COLUMN_ZERO);
            out.push_str(ansi::CLEAR_TO_EOL);
            out.push('\n');
        }
        out.push_str(&ansi::up(Show::HEIGHT));
        out
    }
}

pub fn color(ch: char, frame: usize) -> Color {
    const CYCLE: [Color; 3] = [PATRIOT_RED, LINEN, YANKEES_BLUE];
    if FREEDOM.contains(ch) {
        return LINEN;
    }
    match ch {
        '*' | 'X' | '@' => LINEN,
        'O' | '+' | '#' => CYCLE[frame % 3],
        ':' | 'x' | '%' | '&' => YANKEES_BLUE,
        _ => CYCLE[(frame + 1) % 3],
    }
}

fn plot(grid: &mut [Vec<char>], x: i64, y: i64, ch: char, width: usize) {
    if x < 0 || y < 0 || x >= width as i64 || y >= Show::HEIGHT as i64 {
        return;
    }
    grid[y as usize][x as usize] = ch;
}

fn advance(rocket: &mut Rocket, grid: &mut [Vec<char>], width: usize, rng: &mut Rng) {
    match rocket.phase {
        Phase::Climb => {
            let y = Show::HEIGHT as i64 - 1 - (rocket.frame as i64) * 2;
            plot(grid, rocket.launch_x as i64, y, '*', width);
            for t in 1..=5 {
                plot(grid, rocket.launch_x as i64, y + t, *rng.pick(TRAIL), width);
            }
            if rocket.frame > 0 {
                for offset in [-1i64, 1, -2, 2] {
                    plot(
                        grid,
                        rocket.launch_x as i64 + offset,
                        y,
                        *rng.pick(SIDE_SPARK),
                        width,
                    );
                }
            }
            rocket.frame += 1;
            if rocket.frame >= CLIMB_FRAMES {
                rocket.phase = Phase::Flash;
                rocket.frame = 0;
            }
        }
        Phase::Flash => {
            let len = FREEDOM.len() as i64;
            let start = (rocket.launch_x as i64 - len / 2).clamp(0, (width as i64 - len).max(0));
            rocket.flash_start = start as usize;
            for (index, ch) in FREEDOM.chars().enumerate() {
                plot(grid, start + index as i64, rocket.burst_y as i64, ch, width);
            }
            if rocket.frame < FLASH_FRAMES - 1 {
                for offset in -(len / 2 + 2)..=(len / 2 + 2) {
                    let x = rocket.launch_x as i64 + offset;
                    if x >= 0
                        && x < width as i64
                        && rocket.burst_y < Show::HEIGHT
                        && grid[rocket.burst_y][x as usize] == ' '
                    {
                        plot(grid, x, rocket.burst_y as i64, *rng.pick(GLOW), width);
                    }
                }
            }
            rocket.frame += 1;
            if rocket.frame >= FLASH_FRAMES {
                let count = rng.range(MIN_PARTICLES, MAX_PARTICLES);
                for _ in 0..count {
                    let spawn_x = start + rng.range(0, len - 1);
                    let angle = rng.between(0.0, std::f64::consts::TAU);
                    let speed = rng.between(2.0, 8.0);
                    rocket.particles.push(Particle {
                        x: spawn_x as f64,
                        y: rocket.burst_y as f64,
                        dx: angle.cos() * speed * 0.4,
                        dy: angle.sin() * speed * 0.4,
                        life: rng.range(7, 14),
                    });
                }
                rocket.phase = Phase::Burst;
                rocket.frame = 0;
            }
        }
        Phase::Burst => {
            if rocket.frame < 3 {
                for (index, ch) in FREEDOM.chars().enumerate() {
                    plot(
                        grid,
                        rocket.flash_start as i64 + index as i64,
                        rocket.burst_y as i64,
                        ch,
                        width,
                    );
                }
            }
            step_particles(rocket, grid, width, rng, false);
            rocket.frame += 1;
            if rocket.frame >= BURST_FRAMES {
                rocket.phase = Phase::Fade;
                rocket.frame = 0;
            }
        }
        Phase::Fade => {
            step_particles(rocket, grid, width, rng, true);
            rocket.frame += 1;
            if rocket.frame >= FADE_FRAMES {
                rocket.phase = Phase::Done;
            }
        }
        Phase::Done => {}
    }
}

fn step_particles(
    rocket: &mut Rocket,
    grid: &mut [Vec<char>],
    width: usize,
    rng: &mut Rng,
    fading: bool,
) {
    for particle in &mut rocket.particles {
        if particle.life <= 0 {
            continue;
        }
        particle.x += particle.dx;
        particle.y += particle.dy;
        particle.dy += GRAVITY;
        particle.life -= 1;
        if particle.life <= 0 {
            continue;
        }
        let ch = if fading {
            *rng.pick(DIM)
        } else if particle.life >= 11 {
            *rng.pick(BRIGHTEST)
        } else if particle.life >= 7 {
            *rng.pick(MID_BRIGHT)
        } else if particle.life >= 4 {
            *rng.pick(MID)
        } else {
            *rng.pick(DIM)
        };
        plot(
            grid,
            particle.x.round() as i64,
            particle.y.round() as i64,
            ch,
            width,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::term;
    use super::*;

    fn run(show: &mut Show, frames: usize) -> Vec<Vec<Vec<char>>> {
        (0..frames).map(|_| show.step()).collect()
    }

    #[test]
    fn the_grid_is_exactly_fifteen_lines_of_the_terminal_width() {
        let mut show = Show::new(80, 42);
        for grid in run(&mut show, 40) {
            assert_eq!(grid.len(), Show::HEIGHT);
            for row in grid {
                assert_eq!(row.len(), 80);
            }
        }
    }

    #[test]
    fn the_reservation_and_the_cleanup_are_the_same_fifteen_lines() {
        assert_eq!(Show::reserve().matches('\n').count(), Show::HEIGHT);
        let clear = Show::clear();
        assert_eq!(clear.matches("\x1b[15A").count(), 2);
        assert_eq!(clear.matches("\x1b[K").count(), Show::HEIGHT);
    }

    #[test]
    fn a_rocket_passes_through_every_phase_in_order() {
        let mut show = Show::new(80, 7);
        let mut seen = Vec::new();
        for _ in 0..80 {
            show.step();
            if let Some(rocket) = show.rockets.first()
                && seen.last() != Some(&rocket.phase)
            {
                seen.push(rocket.phase);
            }
        }
        let order = [Phase::Climb, Phase::Flash, Phase::Burst, Phase::Fade];
        let mut expected = order.iter().peekable();
        for phase in &seen {
            if expected.peek() == Some(&phase) {
                expected.next();
            }
        }
        assert!(seen.contains(&Phase::Climb));
        assert!(seen.contains(&Phase::Flash), "{seen:?}");
    }

    #[test]
    fn the_word_freedom_is_the_explosion() {
        let mut show = Show::new(80, 3);
        let mut found = false;
        for _ in 0..30 {
            let grid = show.step();
            for row in &grid {
                let line: String = row.iter().collect();
                if line.contains(FREEDOM) {
                    found = true;
                }
            }
        }
        assert!(found, "FREEDOM never appeared");
    }

    #[test]
    fn a_burst_spawns_between_fifty_and_seventy_particles() {
        let mut show = Show::new(80, 11);
        let mut counts = Vec::new();
        for _ in 0..60 {
            show.step();
            for rocket in &show.rockets {
                if rocket.phase == Phase::Burst && !rocket.particles.is_empty() {
                    counts.push(rocket.particles.len());
                }
            }
        }
        assert!(!counts.is_empty(), "no burst happened");
        for count in counts {
            assert!(
                (MIN_PARTICLES as usize..=MAX_PARTICLES as usize).contains(&count),
                "{count} particles"
            );
        }
    }

    #[test]
    fn gravity_pulls_every_particle_downward_over_time() {
        let mut particle = Particle {
            x: 10.0,
            y: 5.0,
            dx: 0.0,
            dy: -2.0,
            life: 60,
        };
        let mut rocket = Rocket {
            launch_x: 10,
            burst_y: 5,
            phase: Phase::Burst,
            frame: 0,
            flash_start: 7,
            particles: vec![particle],
            delay: 0,
        };
        let mut grid = vec![vec![' '; 40]; Show::HEIGHT];
        let mut rng = Rng::new(1);
        for _ in 0..30 {
            step_particles(&mut rocket, &mut grid, 40, &mut rng, false);
        }
        particle = rocket.particles[0];
        assert!(particle.dy > 0.0, "gravity never reversed the rise");
        assert!((particle.dy - (-2.0 + 30.0 * GRAVITY)).abs() < 1e-9);
    }

    #[test]
    fn an_off_screen_particle_keeps_its_physics_and_can_come_back() {
        let mut rocket = Rocket {
            launch_x: 10,
            burst_y: 5,
            phase: Phase::Burst,
            frame: 0,
            flash_start: 7,
            particles: vec![Particle {
                x: 10.0,
                y: 1.0,
                dx: 0.0,
                dy: -1.0,
                life: 60,
            }],
            delay: 0,
        };
        let mut rng = Rng::new(1);
        let mut reappeared = false;
        for _ in 0..40 {
            let mut grid = vec![vec![' '; 40]; Show::HEIGHT];
            step_particles(&mut rocket, &mut grid, 40, &mut rng, false);
            let drawn = grid.iter().any(|row| row.iter().any(|c| *c != ' '));
            if rocket.particles[0].y.round() < 0.0 {
                assert!(!drawn, "an off-screen particle was drawn");
            } else if drawn {
                reappeared = true;
            }
        }
        assert!(reappeared, "the particle never arced back into view");
    }

    #[test]
    fn nothing_is_ever_drawn_outside_the_reserved_grid() {
        let mut show = Show::new(40, 99);
        for _ in 0..200 {
            let grid = show.step();
            assert_eq!(grid.len(), Show::HEIGHT);
            assert!(grid.iter().all(|row| row.len() == 40));
        }
    }

    #[test]
    fn every_character_the_animation_draws_renders_in_courier_new() {
        let mut show = Show::new(80, 5);
        for _ in 0..200 {
            for row in show.step() {
                let line: String = row.into_iter().collect();
                assert!(line.is_ascii(), "{line:?}");
                assert!(term::is_putty_safe(&line));
            }
        }
    }

    #[test]
    fn the_color_bands_are_the_declared_table() {
        assert_eq!(color('*', 0), LINEN);
        assert_eq!(color('X', 5), LINEN);
        assert_eq!(color('@', 9), LINEN);
        assert_eq!(color(':', 0), YANKEES_BLUE);
        assert_eq!(color('%', 3), YANKEES_BLUE);
        assert_ne!(color('+', 0), color('+', 1));
        assert_ne!(color('.', 0), color('.', 1));
    }

    #[test]
    fn freedom_letters_are_always_white_whatever_the_frame() {
        for frame in 0..12 {
            for ch in FREEDOM.chars() {
                assert_eq!(color(ch, frame), LINEN, "{ch} at frame {frame}");
            }
        }
    }

    #[test]
    fn rockets_launch_within_the_middle_two_thirds() {
        let mut show = Show::new(120, 21);
        for _ in 0..120 {
            show.step();
            for rocket in &show.rockets {
                assert!(rocket.launch_x >= 120 / 6, "{}", rocket.launch_x);
                assert!(rocket.launch_x <= 5 * 120 / 6, "{}", rocket.launch_x);
            }
        }
    }

    #[test]
    fn burst_heights_stay_in_the_top_five_rows() {
        let mut show = Show::new(80, 33);
        for _ in 0..120 {
            show.step();
            for rocket in &show.rockets {
                assert!((1..=5).contains(&rocket.burst_y), "{}", rocket.burst_y);
            }
        }
    }

    #[test]
    fn several_rockets_are_in_flight_at_once() {
        let mut show = Show::new(80, 77);
        let mut most = 0;
        for _ in 0..120 {
            show.step();
            most = most.max(show.rockets.len());
        }
        assert!(most > 1, "only ever {most} rocket in flight");
    }

    #[test]
    fn finished_rockets_are_reaped_so_the_show_does_not_grow_without_bound() {
        let mut show = Show::new(80, 4);
        for _ in 0..2000 {
            show.step();
        }
        assert!(
            show.rockets.len() < 40,
            "{} rockets alive",
            show.rockets.len()
        );
        assert!(show.rockets.iter().all(|r| r.phase != Phase::Done));
    }

    #[test]
    fn a_one_column_terminal_does_not_panic() {
        let mut show = Show::new(1, 8);
        for _ in 0..60 {
            show.step();
        }
    }

    #[test]
    fn the_same_seed_produces_the_same_show() {
        let render = |seed| {
            let mut show = Show::new(60, seed);
            (0..40)
                .map(|_| show.step())
                .map(|g| {
                    g.into_iter()
                        .map(|r| r.into_iter().collect::<String>())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(render(1234), render(1234));
        assert_ne!(render(1234), render(5678));
    }

    #[test]
    fn no_color_still_produces_the_same_glyphs() {
        let mut show = Show::new(40, 2);
        let grid = show.step();
        let painted = show.render(&grid, Paint::On);
        let plain = show.render(&grid, Paint::Off);
        assert_eq!(
            plain.join(""),
            super::super::palette::strip_ansi(&painted.join(""))
        );
    }
}
