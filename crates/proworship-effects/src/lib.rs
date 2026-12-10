//! Particle/background effect simulation, ported from the real app's canvas-based
//! `effectRenderer.ts` (26 effect types total) - starting with the simplest, most
//! commonly used ones (snow, stars, rain, bubbles) per the plan's "ship the highest-use effects
//! first" roadmap note. Deliberately GPU-agnostic: this crate just advances particle
//! state each frame; `proworship-compositor` (or, for now, its examples) owns the actual
//! wgpu render pass that draws the result.

/// One simulated particle - position/size/alpha in normalized `[0, 1]` canvas space, so
/// the renderer can scale to whatever the actual output resolution is.
#[derive(Debug, Clone, Copy)]
pub struct Particle {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub alpha: f32,
}

pub trait Effect {
    fn update(&mut self, dt: f32);
    fn particles(&self) -> &[Particle];
}

/// Simple deterministic PRNG (xorshift) so effects are reproducible in tests without
/// pulling in a `rand` dependency for something this small.
struct SmallRng(u32);
impl SmallRng {
    fn new(seed: u32) -> Self {
        Self(seed.max(1))
    }
    fn next_f32(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 as f64 / u32::MAX as f64) as f32
    }
}

/// Falling snow: particles drift downward (with slight horizontal sway) and wrap back
/// to the top when they pass the bottom edge.
pub struct Snow {
    particles: Vec<Particle>,
    velocities: Vec<(f32, f32)>,
    phases: Vec<f32>,
    time: f32,
}

impl Snow {
    pub fn new(count: usize, seed: u32) -> Self {
        let mut rng = SmallRng::new(seed);
        let mut particles = Vec::with_capacity(count);
        let mut velocities = Vec::with_capacity(count);
        let mut phases = Vec::with_capacity(count);
        for _ in 0..count {
            particles.push(Particle {
                x: rng.next_f32(),
                y: rng.next_f32(),
                size: 0.004 + rng.next_f32() * 0.01,
                alpha: 0.5 + rng.next_f32() * 0.5,
            });
            velocities.push((0.0, 0.05 + rng.next_f32() * 0.1));
            phases.push(rng.next_f32() * std::f32::consts::TAU);
        }
        Self {
            particles,
            velocities,
            phases,
            time: 0.0,
        }
    }
}

impl Effect for Snow {
    fn update(&mut self, dt: f32) {
        self.time += dt;
        for (i, p) in self.particles.iter_mut().enumerate() {
            let (_, vy) = self.velocities[i];
            p.x += (self.time * 0.6 + self.phases[i]).sin() * 0.05 * dt;
            p.y += vy * dt;
            if p.y > 1.0 {
                p.y -= 1.0;
            }
            p.x = p.x.rem_euclid(1.0);
        }
    }

    fn particles(&self) -> &[Particle] {
        &self.particles
    }
}

/// Twinkling stars: fixed positions, sinusoidally varying alpha ("twinkle") per particle
/// at its own phase/speed so they don't all pulse in lockstep.
pub struct Stars {
    particles: Vec<Particle>,
    base_alpha: Vec<f32>,
    phases: Vec<f32>,
    speeds: Vec<f32>,
    time: f32,
}

impl Stars {
    pub fn new(count: usize, seed: u32) -> Self {
        let mut rng = SmallRng::new(seed);
        let mut particles = Vec::with_capacity(count);
        let mut base_alpha = Vec::with_capacity(count);
        let mut phases = Vec::with_capacity(count);
        let mut speeds = Vec::with_capacity(count);
        for _ in 0..count {
            let alpha = 0.4 + rng.next_f32() * 0.6;
            particles.push(Particle {
                x: rng.next_f32(),
                y: rng.next_f32(),
                size: 0.002 + rng.next_f32() * 0.004,
                alpha,
            });
            base_alpha.push(alpha);
            phases.push(rng.next_f32() * std::f32::consts::TAU);
            speeds.push(0.5 + rng.next_f32() * 1.5);
        }
        Self {
            particles,
            base_alpha,
            phases,
            speeds,
            time: 0.0,
        }
    }
}

impl Effect for Stars {
    fn update(&mut self, dt: f32) {
        self.time += dt;
        for (i, p) in self.particles.iter_mut().enumerate() {
            let twinkle =
                ((self.time * self.speeds[i] + self.phases[i]).sin() * 0.5 + 0.5).powf(2.0);
            p.alpha = self.base_alpha[i] * (0.3 + 0.7 * twinkle);
        }
    }

    fn particles(&self) -> &[Particle] {
        &self.particles
    }
}

/// Falling rain: straight vertical streaks (no horizontal sway, unlike snow) at
/// per-drop randomized speed/length, ported from the real `initRain`/`drawRain`'s
/// `checkOffscreen` wrap - when a drop falls fully past the bottom edge it reappears
/// above the top *at a new random x*, not the same column (unlike Snow, which keeps its
/// x and only wraps y).
pub struct Rain {
    particles: Vec<Particle>,
    speeds: Vec<f32>,
    lengths: Vec<f32>,
    rng: SmallRng,
}

impl Rain {
    pub fn new(count: usize, seed: u32) -> Self {
        let mut rng = SmallRng::new(seed);
        let mut particles = Vec::with_capacity(count);
        let mut speeds = Vec::with_capacity(count);
        let mut lengths = Vec::with_capacity(count);
        for _ in 0..count {
            let length = 0.02 + rng.next_f32() * 0.02;
            // `Particle.size` doubles as streak length here (rendering a short vertical
            // line rather than a soft dot is the renderer's job, same as the real
            // canvas's separate drawRain path) - real speed is `item.speed *
            // random(0.5, 1)`; normalized so rain visibly falls faster than snow.
            particles.push(Particle {
                x: rng.next_f32(),
                y: rng.next_f32(),
                size: length,
                alpha: 0.4 + rng.next_f32() * 0.3,
            });
            speeds.push(0.6 + rng.next_f32() * 0.6);
            lengths.push(length);
        }
        Self {
            particles,
            speeds,
            lengths,
            rng,
        }
    }
}

impl Effect for Rain {
    fn update(&mut self, dt: f32) {
        for i in 0..self.particles.len() {
            self.particles[i].y += self.speeds[i] * dt;

            // port of `checkOffscreen`: wraps once the drop's trailing edge clears the
            // bottom, reappearing above the top at a freshly randomized x
            if self.particles[i].y - self.lengths[i] > 1.0 {
                self.particles[i].y = -self.lengths[i];
                self.particles[i].x = self.rng.next_f32();
            }
        }
    }

    fn particles(&self) -> &[Particle] {
        &self.particles
    }
}

/// Rising, pulsing colored discs, using FreeShow's default bubble parameters:
/// size 20px + 10px variation floor, speed 1, pulseSpeed 1 on a 1920x1080 canvas.
/// Positions are normalized per axis; `Particle.size` is a radius divided by 1080.
/// Colors are sRGB triples matching the source's random `hsla(hue,100%,70%,0.2)`.
/// Unlike the source's per-frame horizontal drift, drift is time-scaled at its 16ms
/// reference rate so refresh rate does not change the path. Custom effect settings
/// and hot parameter updates are not implemented yet.
pub struct Bubbles {
    particles: Vec<Particle>,
    radii: Vec<f32>,
    speeds: Vec<f32>,
    drifts: Vec<f32>,
    phases: Vec<f32>,
    pulse_speeds: Vec<f32>,
    colors: Vec<[f32; 3]>,
    time: f32,
    rng: SmallRng,
}

impl Bubbles {
    pub fn new(count: usize, seed: u32) -> Self {
        let mut rng = SmallRng::new(seed);
        let mut particles = Vec::with_capacity(count);
        let mut radii = Vec::with_capacity(count);
        let mut speeds = Vec::with_capacity(count);
        let mut drifts = Vec::with_capacity(count);
        let mut phases = Vec::with_capacity(count);
        let mut pulse_speeds = Vec::with_capacity(count);
        let mut colors = Vec::with_capacity(count);
        for _ in 0..count {
            let x = rng.next_f32();
            let y = rng.next_f32();
            let radius = (rng.next_f32() * 20.0 + 10.0) / 1080.0;
            pulse_speeds.push(rng.next_f32() * 0.2 + 0.1); // radians/second, not /millisecond
            phases.push(rng.next_f32() * std::f32::consts::TAU);
            speeds.push((0.2 + rng.next_f32() * 0.5) / 1080.0);
            drifts.push((rng.next_f32() - 0.5) / 1920.0);
            // HSL with S=1, L=0.7: chroma=0.6, minimum channel=0.4.
            let hue = rng.next_f32() * 6.0;
            let secondary = 0.6 * (1.0 - (hue % 2.0 - 1.0).abs());
            let rgb = match hue as u32 {
                0 => [0.6, secondary, 0.0],
                1 => [secondary, 0.6, 0.0],
                2 => [0.0, 0.6, secondary],
                3 => [0.0, secondary, 0.6],
                4 => [secondary, 0.0, 0.6],
                _ => [0.6, 0.0, secondary],
            };
            colors.push(rgb.map(|v| v + 0.4));
            radii.push(radius);
            particles.push(Particle {
                x,
                y,
                size: radius,
                alpha: 0.2,
            });
        }
        Self {
            particles,
            radii,
            speeds,
            drifts,
            phases,
            pulse_speeds,
            colors,
            time: 0.0,
            rng,
        }
    }

    /// One stable sRGB color per particle (same ordering as `particles()`).
    pub fn colors(&self) -> &[[f32; 3]] {
        &self.colors
    }
}

impl Effect for Bubbles {
    fn update(&mut self, dt: f32) {
        if !dt.is_finite() || dt < 0.0 {
            return;
        }
        // Same 100ms pause cap as EffectRender.start(); this API takes seconds.
        let dt = dt.min(0.1);
        self.time += dt;
        for (i, p) in self.particles.iter_mut().enumerate() {
            p.size = self.radii[i]
                * (1.0 + 0.3 * (self.time * self.pulse_speeds[i] + self.phases[i]).sin());
            p.y -= self.speeds[i] * dt / 0.016;
            p.x += self.drifts[i] * dt / 0.016;
            // checkOffscreen(..., true) tests the base radius, not the pulsed one.
            // Horizontal drift is not wrapped by the source.
            if p.y + self.radii[i] < 0.0 {
                p.y = 1.0 + self.radii[i];
                p.x = self.rng.next_f32();
            }
        }
    }

    fn particles(&self) -> &[Particle] {
        &self.particles
    }
}

/// Soft drifting fog clouds - large, low-opacity white blobs ("rgba(255,255,255,opacity)"
/// in the real source, never colored, unlike Bubbles) that drift horizontally and wrap
/// at either screen edge, ported from the real `initFog`/`drawFog`. Per-cloud radius is
/// the item's base size times 0.8-1.2x, opacity the base opacity times 0.8-1.2x, and
/// speed the *negative* of the item's configured speed times 0.6-1.0x (the real source's
/// `cloud.speed = -speed * (0.6 + random()*0.4)`). Vertical position gets a small,
/// unbounded drift exactly as the real source does (`offsetY += drift * deltaTime`, no
/// vertical wrap) - real fog items keep this bounded in practice via a small per-cloud
/// `drift` magnitude and a short enough session, not an explicit clamp; this port
/// deliberately doesn't invent one either, to stay faithful to the real behavior.
pub struct Fog {
    particles: Vec<Particle>,
    radii: Vec<f32>,
    speeds: Vec<f32>,
    drifts: Vec<f32>,
}

const FOG_BASE_RADIUS: f32 = 80.0 / 1920.0; // real default item.size-ish scale, normalized
const FOG_BASE_OPACITY: f32 = 0.08; // real default item.opacity
const FOG_BASE_SPEED: f32 = 20.0 / 1920.0; // normalized canvas-widths/second

impl Fog {
    pub fn new(count: usize, seed: u32) -> Self {
        let mut rng = SmallRng::new(seed);
        let mut particles = Vec::with_capacity(count);
        let mut radii = Vec::with_capacity(count);
        let mut speeds = Vec::with_capacity(count);
        let mut drifts = Vec::with_capacity(count);
        for _ in 0..count {
            let radius = (0.8 + rng.next_f32() * 0.4) * FOG_BASE_RADIUS;
            let opacity = (0.8 + rng.next_f32() * 0.4) * FOG_BASE_OPACITY;
            let speed = -(0.6 + rng.next_f32() * 0.4) * FOG_BASE_SPEED;
            let drift = (rng.next_f32() - 0.5) * 0.1 / 1080.0;
            particles.push(Particle {
                x: rng.next_f32(),
                y: rng.next_f32(),
                size: radius,
                alpha: opacity,
            });
            radii.push(radius);
            speeds.push(speed);
            drifts.push(drift);
        }
        Self {
            particles,
            radii,
            speeds,
            drifts,
        }
    }
}

impl Effect for Fog {
    fn update(&mut self, dt: f32) {
        if !dt.is_finite() || dt < 0.0 {
            return;
        }
        let dt = dt.min(0.1);
        for (i, p) in self.particles.iter_mut().enumerate() {
            p.x += self.speeds[i] * dt / 0.016;
            p.y += self.drifts[i] * dt / 0.016;

            let r = self.radii[i];
            if p.x > 1.0 + r {
                p.x = -r;
            } else if p.x < -r {
                p.x = 1.0 + r;
            }
        }
    }

    fn particles(&self) -> &[Particle] {
        &self.particles
    }
}

/// Swaying grass blades, ported from the real `initGrass`/`drawGrass`'s wind-sway
/// simulation. The real rendering draws each blade as a tapered, segmented, gradient-
/// filled triangle that bends more sharply near its tip (`swayAmount * progress^2`); this
/// crate stays GPU-agnostic and particle-based, so each blade is represented here as a
/// single straight leaning stroke (anchored at the ground, angled by the current sway) -
/// a deliberate, documented simplification of the real curved/tapered shape, same spirit
/// as Rain's dots standing in for `ctx.lineTo` strokes. The wind-sway *simulation itself*
/// (per-blade `windOffset`/`windSpeed`/`maxSway`, `sin(time * windSpeed + windOffset) *
/// maxSway`) is ported exactly.
pub struct Grass {
    particles: Vec<Particle>,
    anchors: Vec<f32>,   // ground x position, normalized
    heights: Vec<f32>,   // normalized full blade height
    max_sways: Vec<f32>, // normalized max tip sway amplitude
    wind_offsets: Vec<f32>,
    wind_speeds: Vec<f32>,
    angles: Vec<f32>, // current lean angle (radians, 0 = straight up), recomputed each frame
    base_y: f32,
    time: f32,
}

const GRASS_BASE_HEIGHT: f32 = 60.0 / 1080.0;
const GRASS_WIND_STRENGTH: f32 = 0.5;
const GRASS_WIND_SPEED: f32 = 1.0;

impl Grass {
    pub fn new(count: usize, seed: u32) -> Self {
        Self::with_base_y(count, seed, 1.0)
    }

    /// `base_y` is the ground line blades are anchored to (normalized, matching the
    /// real `item.offset ?? 1` - the default anchors grass to the bottom edge).
    pub fn with_base_y(count: usize, seed: u32, base_y: f32) -> Self {
        let mut rng = SmallRng::new(seed);
        let mut particles = Vec::with_capacity(count);
        let mut anchors = Vec::with_capacity(count);
        let mut heights = Vec::with_capacity(count);
        let mut max_sways = Vec::with_capacity(count);
        let mut wind_offsets = Vec::with_capacity(count);
        let mut wind_speeds = Vec::with_capacity(count);
        let count_f = (count.max(1)) as f32;
        for i in 0..count {
            // real: x = (width/count)*i + random()*(width/count) - one evenly spaced
            // slot per blade, with a random jitter inside that slot
            let anchor_x = (i as f32 + rng.next_f32()) / count_f;
            let height = GRASS_BASE_HEIGHT * (1.0 + (rng.next_f32() - 0.5)); // heightVar=1 -> +/-50%
            let max_sway = GRASS_WIND_STRENGTH * (height / GRASS_BASE_HEIGHT) * (15.0 / 1920.0);
            anchors.push(anchor_x);
            heights.push(height);
            max_sways.push(max_sway);
            wind_offsets.push(rng.next_f32() * std::f32::consts::TAU);
            wind_speeds.push(GRASS_WIND_SPEED * (0.8 + rng.next_f32() * 0.4));
            particles.push(Particle {
                x: anchor_x,
                y: base_y - height * 0.5,
                size: height * 0.5,
                alpha: 1.0,
            });
        }
        let angles = vec![0.0; count];
        Self {
            particles,
            anchors,
            heights,
            max_sways,
            wind_offsets,
            wind_speeds,
            angles,
            base_y,
            time: 0.0,
        }
    }

    /// Current lean angle per blade (radians, same ordering as `particles()`) - needed
    /// separately from `Particle` since the base struct has no rotation field.
    pub fn angles(&self) -> &[f32] {
        &self.angles
    }
}

impl Effect for Grass {
    fn update(&mut self, dt: f32) {
        if !dt.is_finite() || dt < 0.0 {
            return;
        }
        let dt = dt.min(0.1);
        self.time += dt;
        for i in 0..self.particles.len() {
            let sway =
                (self.time * self.wind_speeds[i] + self.wind_offsets[i]).sin() * self.max_sways[i];
            self.angles[i] = sway.atan2(self.heights[i]);
            // leaning stroke's center sits midway between the ground anchor and the
            // swayed tip, same as a straight line from (anchor_x, base_y) to
            // (anchor_x + sway, base_y - height)
            self.particles[i].x = self.anchors[i] + sway * 0.5;
            self.particles[i].y = self.base_y - self.heights[i] * 0.5;
        }
    }

    fn particles(&self) -> &[Particle] {
        &self.particles
    }
}

const CONFETTI_REF_WIDTH: f32 = 1920.0;
const CONFETTI_REF_HEIGHT: f32 = 1080.0;

/// One confetti piece's physics state - deliberately *not* folded into parallel `Vec`s
/// the way Bubbles/Fog/Grass are, because the real `createConfettiBurstParticle`/
/// `createConfettiFallingParticle` bags together far more per-particle fields (burst vs.
/// falling physics, per-axis sway/wobble/spin phases) than those simpler effects need -
/// a single struct per particle is the more faithful, more readable mirror of that real
/// bespoke object shape.
#[derive(Clone, Copy)]
struct ConfettiState {
    vx: f32,
    vy: f32,
    in_burst: bool,
    drag: f32,
    gravity: f32,
    fall_speed: f32,
    speed_y: f32,
    speed_x: f32,
    angular_speed: f32,
    wobble_speed: f32,
    sway_phase: f32,
    sway_speed: f32,
    half_width: f32,
    half_height: f32,
    is_circle: bool,
    color: [f32; 3],
}

/// The real app's default confetti palette (`getConfettiColors`'s fallback list, used
/// whenever `item.color` is unset) - 12 fixed hex colors, ported as sRGB float triples.
const CONFETTI_PALETTE: [[f32; 3]; 12] = [
    [0.957, 0.263, 0.212],  // #f44336
    [0.914, 0.118, 0.388],  // #e91e63
    [0.612, 0.153, 0.690],  // #9c27b0
    [0.247, 0.3176, 0.710], // #3f51b5
    [0.129, 0.588, 0.953],  // #2196f3
    [0.0, 0.737, 0.831],    // #00bcd4
    [0.298, 0.686, 0.314],  // #4caf50
    [1.0, 0.922, 0.231],    // #ffeb3b
    [1.0, 0.596, 0.0],      // #ff9800
    [1.0, 0.341, 0.133],    // #ff5722
    [0.878, 0.251, 0.984],  // #e040fb
    [0.0, 0.902, 0.463],    // #00e676
];

/// Bursting/falling confetti, ported from the real `initConfetti`/`createConfettiBurstParticle`/
/// `createConfettiFallingParticle`/`drawConfetti`. Each piece launches upward from bottom-center
/// in a narrow cone (`-90deg +/- ~35.5deg`), decelerates under drag+gravity until its descent
/// speed reaches its target fall speed, then switches to a gentle swaying fall exactly like the
/// real source's `inBurst` flag flip. Rendering-relevant state the base `Particle` struct has no
/// room for - per-piece half-width/half-height, circle-vs-rect shape, current rotation, and the
/// real "3D flip" cosine-of-wobble vertical squash (`ctx.scale(1, cos(wobble))`) - is exposed via
/// side-channel accessors, the same pattern `Bubbles::colors()`/`Grass::angles()` already use.
/// Always loops (respawns off-screen pieces as new falling particles) rather than modeling the
/// real `item.loop === false` one-shot-then-remove case, matching this crate's existing
/// ambient-background-effect convention (Fog/Grass never remove particles either).
pub struct Confetti {
    particles: Vec<Particle>,
    states: Vec<ConfettiState>,
    rotations: Vec<f32>,
    wobble_phases: Vec<f32>,
    flip_scales: Vec<f32>,
    rng: SmallRng,
}

/// One freshly created piece's position/physics/rotation/wobble-phase, bundled so
/// `burst_particle`/`falling_particle` have one return value instead of four.
struct ConfettiSpawn {
    particle: Particle,
    state: ConfettiState,
    rotation: f32,
    wobble_phase: f32,
}

impl Confetti {
    pub fn new(count: usize, seed: u32) -> Self {
        let mut rng = SmallRng::new(seed);
        let mut particles = Vec::with_capacity(count);
        let mut states = Vec::with_capacity(count);
        let mut rotations = Vec::with_capacity(count);
        let mut wobble_phases = Vec::with_capacity(count);
        let mut flip_scales = Vec::with_capacity(count);
        for _ in 0..count {
            let spawn = Self::burst_particle(&mut rng);
            particles.push(spawn.particle);
            states.push(spawn.state);
            rotations.push(spawn.rotation);
            wobble_phases.push(spawn.wobble_phase);
            flip_scales.push(spawn.wobble_phase.cos());
        }
        Self {
            particles,
            states,
            rotations,
            wobble_phases,
            flip_scales,
            rng,
        }
    }

    fn shape_and_size(rng: &mut SmallRng) -> (bool, f32, f32) {
        let is_circle = rng.next_f32() < 0.2;
        // The real source draws its second `Math.random()` only when the piece isn't a
        // circle - an independent draw, not a remaining-probability split.
        let is_strip = !is_circle && rng.next_f32() < 0.35;
        let width = if is_strip {
            4.0 + rng.next_f32() * 3.0
        } else {
            8.0 + rng.next_f32() * 6.0
        };
        let height = if is_strip {
            12.0 + rng.next_f32() * 10.0
        } else if is_circle {
            7.0 + rng.next_f32() * 4.0
        } else {
            6.0 + rng.next_f32() * 5.0
        };
        (
            is_circle,
            width * 0.5 / CONFETTI_REF_WIDTH,
            height * 0.5 / CONFETTI_REF_HEIGHT,
        )
    }

    fn random_color(rng: &mut SmallRng) -> [f32; 3] {
        CONFETTI_PALETTE
            [(rng.next_f32() * CONFETTI_PALETTE.len() as f32) as usize % CONFETTI_PALETTE.len()]
    }

    fn burst_particle(rng: &mut SmallRng) -> ConfettiSpawn {
        let (is_circle, half_width, half_height) = Self::shape_and_size(rng);
        let burst_angle = -std::f32::consts::FRAC_PI_2 + (rng.next_f32() * 2.0 - 1.0) * 0.62;
        let burst_power = (40.0 + rng.next_f32() * 28.0).clamp(26.0, 170.0); // 40-68 * clamp(speed, 0.65, 2.5), speed=1
        let vx = burst_angle.cos() * burst_power / CONFETTI_REF_WIDTH;
        let vy = burst_angle.sin() * burst_power / CONFETTI_REF_HEIGHT;
        let fall_speed = 1.8 + rng.next_f32() * 2.4;
        let particle = Particle {
            x: 0.5 + (rng.next_f32() * 70.0 - 35.0) / CONFETTI_REF_WIDTH,
            y: 1.0 + rng.next_f32() * 20.0 / CONFETTI_REF_HEIGHT,
            size: half_width * 2.0,
            alpha: 1.0,
        };
        let state = ConfettiState {
            vx,
            vy,
            in_burst: true,
            drag: 0.965,
            gravity: 0.42 / CONFETTI_REF_HEIGHT,
            fall_speed: fall_speed / CONFETTI_REF_HEIGHT,
            speed_y: fall_speed / CONFETTI_REF_HEIGHT,
            speed_x: (rng.next_f32() * 1.6 - 0.8) / CONFETTI_REF_WIDTH,
            angular_speed: rng.next_f32() * 0.32 - 0.16,
            wobble_speed: 0.1 + rng.next_f32() * 0.15,
            sway_phase: rng.next_f32() * std::f32::consts::TAU,
            sway_speed: 0.01 + rng.next_f32() * 0.02,
            half_width,
            half_height,
            is_circle,
            color: Self::random_color(rng),
        };
        ConfettiSpawn {
            particle,
            state,
            rotation: rng.next_f32() * std::f32::consts::TAU,
            wobble_phase: rng.next_f32() * std::f32::consts::TAU,
        }
    }

    fn falling_particle(rng: &mut SmallRng) -> ConfettiSpawn {
        let (is_circle, half_width, half_height) = Self::shape_and_size(rng);
        let fall_speed = 1.8 + rng.next_f32() * 2.4;
        let particle = Particle {
            x: (20.0 + rng.next_f32() * (CONFETTI_REF_WIDTH - 40.0)) / CONFETTI_REF_WIDTH,
            y: -(rng.next_f32() * 70.0 + 10.0) / CONFETTI_REF_HEIGHT,
            size: half_width * 2.0,
            alpha: 1.0,
        };
        let state = ConfettiState {
            vx: 0.0,
            vy: 0.0,
            in_burst: false,
            drag: 1.0,
            gravity: 0.0,
            fall_speed: fall_speed / CONFETTI_REF_HEIGHT,
            speed_y: fall_speed / CONFETTI_REF_HEIGHT,
            speed_x: (rng.next_f32() * 1.6 - 0.8) / CONFETTI_REF_WIDTH,
            angular_speed: rng.next_f32() * 0.12 - 0.06,
            wobble_speed: 0.04 + rng.next_f32() * 0.08,
            sway_phase: rng.next_f32() * std::f32::consts::TAU,
            sway_speed: 0.01 + rng.next_f32() * 0.02,
            half_width,
            half_height,
            is_circle,
            color: Self::random_color(rng),
        };
        ConfettiSpawn {
            particle,
            state,
            rotation: rng.next_f32() * std::f32::consts::TAU,
            wobble_phase: rng.next_f32() * std::f32::consts::TAU,
        }
    }

    /// Current rotation angle per piece (radians), same ordering as `particles()` - needed
    /// separately from `Particle` since the base struct has no rotation field.
    pub fn rotations(&self) -> &[f32] {
        &self.rotations
    }

    /// The real "3D flip" squash factor per piece (`cos(wobble)`, -1..1) - multiplies a
    /// piece's local vertical extent before rotation, the same order the real
    /// `ctx.rotate(angle); ctx.scale(1, flipScale)` composes in.
    pub fn flip_scales(&self) -> &[f32] {
        &self.flip_scales
    }

    /// Half-width/half-height per piece, normalized `[0,1]` canvas-fraction units matching
    /// `particles()`'s position space - a filled circle's `half_height` is meaningless (the
    /// real source only ever reads `p.w` for a circle's radius) and should be ignored by
    /// callers when `is_circle(i)` is true.
    pub fn half_extents(&self) -> Vec<(f32, f32)> {
        self.states
            .iter()
            .map(|s| (s.half_width, s.half_height))
            .collect()
    }

    pub fn is_circle(&self, index: usize) -> bool {
        self.states[index].is_circle
    }

    /// One stable sRGB color per piece (same ordering as `particles()`).
    pub fn colors(&self) -> Vec<[f32; 3]> {
        self.states.iter().map(|s| s.color).collect()
    }
}

impl Effect for Confetti {
    fn update(&mut self, dt: f32) {
        if !dt.is_finite() || dt < 0.0 {
            return;
        }
        let frame_dt = dt.min(0.1) / 0.016;
        for i in 0..self.particles.len() {
            let s = &mut self.states[i];
            let p = &mut self.particles[i];

            if s.in_burst {
                s.vx *= s.drag.powf(frame_dt);
                s.vy = s.vy * s.drag.powf(frame_dt) + s.gravity * frame_dt;
                p.x += s.vx * frame_dt;
                p.y += s.vy * frame_dt;
                if s.vy > 0.0 && s.vy >= s.fall_speed {
                    s.in_burst = false;
                    s.speed_y = s.fall_speed;
                    s.speed_x = s.vx * 0.25;
                }
            } else {
                p.y += s.speed_y * frame_dt;
                p.x += (s.speed_x + s.sway_phase.sin() * 0.9 / CONFETTI_REF_WIDTH) * frame_dt;
            }

            let margin = s.half_width + 4.0 / CONFETTI_REF_WIDTH;
            if p.x < margin {
                p.x = margin;
                if s.in_burst {
                    s.vx = s.vx.abs() * 0.3;
                } else {
                    s.speed_x = s.speed_x.abs();
                }
            } else if p.x > 1.0 - margin {
                p.x = 1.0 - margin;
                if s.in_burst {
                    s.vx = -s.vx.abs() * 0.3;
                } else {
                    s.speed_x = -s.speed_x.abs();
                }
            }

            s.sway_phase += s.sway_speed * frame_dt;
            let spin_rate = if s.in_burst { 2.0 } else { 1.0 };
            self.rotations[i] += s.angular_speed * spin_rate * frame_dt;

            // Off-screen bottom: always respawn as a new falling piece (this crate's
            // ambient-background convention - see the struct doc comment on why this
            // doesn't model the real `item.loop === false` removal case).
            if p.y > 1.0 + 30.0 / CONFETTI_REF_HEIGHT {
                let spawn = Self::falling_particle(&mut self.rng);
                self.particles[i] = spawn.particle;
                self.states[i] = spawn.state;
                self.rotations[i] = spawn.rotation;
                self.wobble_phases[i] = spawn.wobble_phase;
                self.flip_scales[i] = spawn.wobble_phase.cos();
                continue;
            }

            self.wobble_phases[i] += self.states[i].wobble_speed * spin_rate * frame_dt;
            self.flip_scales[i] = self.wobble_phases[i].cos();
        }
    }

    fn particles(&self) -> &[Particle] {
        &self.particles
    }
}

const FIREWORKS_REF_WIDTH: f32 = 1920.0;
const FIREWORKS_REF_HEIGHT: f32 = 1080.0;
/// Fixed particle-pool capacity. The real source grows `particles: any[]` unboundedly
/// (rockets + however many burst particles each explosion creates); this crate keeps every
/// effect's particle count fixed for the lifetime of the simulation (matching Snow/Fog/
/// Grass/Confetti), so Fireworks instead uses a fixed pool of dormant/active slots -
/// `alpha: 0.0` for a dormant slot hides it without needing a variable-length `Vec`. When
/// an explosion would need more slots than are currently dormant, it simply gets fewer
/// burst particles than the real source would spawn - a documented capacity simplification,
/// not a physics difference.
const FIREWORKS_POOL_SIZE: usize = 240;
/// The real `item.count ?? 5` default, which sets how often a new rocket launches
/// (`cooldown = 100 - count + random()*10` frame-units).
const FIREWORKS_DEFAULT_COUNT: f32 = 5.0;

fn hsl_to_rgb(hue_degrees: f32, saturation: f32, lightness: f32) -> [f32; 3] {
    let h = hue_degrees.rem_euclid(360.0) / 360.0;
    if saturation <= 0.0 {
        return [lightness, lightness, lightness];
    }
    let q = if lightness < 0.5 {
        lightness * (1.0 + saturation)
    } else {
        lightness + saturation - lightness * saturation
    };
    let p = 2.0 * lightness - q;
    let hue_to_rgb = |p: f32, q: f32, mut t: f32| -> f32 {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [
        hue_to_rgb(p, q, h + 1.0 / 3.0),
        hue_to_rgb(p, q, h),
        hue_to_rgb(p, q, h - 1.0 / 3.0),
    ]
}

/// Per-slot physics state - a rocket climbing under its own locked-in gravity, or a burst
/// particle fading out as its `life` runs down. `hue`/`color` are both set once at spawn
/// and never change afterward (only alpha does) - `hue` is kept as its own field (matching
/// the real source's cached `p.hue`, read back by `explode` for its dual-tone jitter) rather
/// than derived from `color`, since reconstructing a hue from an already-rounded RGB would
/// be a needless, lossier detour around a number the real source simply remembers.
#[derive(Clone, Copy)]
struct FireworkState {
    vx: f32,
    vy: f32,
    gravity: f32,
    life: f32,
    max_life: f32,
    is_rocket: bool,
    active: bool,
    hue: f32,
    color: [f32; 3],
}

/// Launching rocket + burst-explosion fireworks, ported from the real `initFireworks`/
/// `createRocket`/`explode`/`drawFireworks`. A rocket launches from a random point along
/// the bottom edge with just enough upward velocity to reach a randomized target height
/// (`vy = -sqrt(2*gravity*heightOffset)`, real projectile-motion math, not an approximation),
/// climbs under gravity until it starts falling back down (`vy > 0`) or its life runs out,
/// then explodes into 50-99 burst particles in a random direction/speed, fading out as
/// their own `life` counts down. Burst color is mostly one random hue per explosion, with a
/// 40% chance of a second complementary-ish hue mixed in (`isDualTone`), each particle
/// jittered a few degrees around whichever hue it drew - ported exactly.
///
/// **Deliberately simplified**: no trail rendering (the real source strokes a polyline
/// through each particle's recent positions - a different rendering primitive from every
/// other effect ported so far; dropped the same way Rain's dots stand in for its real line
/// strokes). Fixed particle-pool capacity rather than the real source's unbounded particle
/// array - see `FIREWORKS_POOL_SIZE`'s doc comment. `item.speed`/`item.size`/`item.offset`
/// aren't exposed as configurable parameters (matching every other effect's "pick the real
/// default behavior, don't model per-instance config yet" convention) - including a real
/// source quirk ported faithfully rather than "fixed": `createRocket` and `explode` read
/// the *same* `item.speed` field but fall back to *different* defaults (`?? 1` vs. `?? 0.5`)
/// when it's unset, so this port hardcodes those two different constants to match.
pub struct Fireworks {
    particles: Vec<Particle>,
    states: Vec<FireworkState>,
    cooldown: f32,
    rng: SmallRng,
}

impl Fireworks {
    pub fn new(seed: u32) -> Self {
        let particles = vec![
            Particle {
                x: 0.0,
                y: 0.0,
                size: 0.0,
                alpha: 0.0
            };
            FIREWORKS_POOL_SIZE
        ];
        let states = vec![
            FireworkState {
                vx: 0.0,
                vy: 0.0,
                gravity: 0.0,
                life: 0.0,
                max_life: 1.0,
                is_rocket: false,
                active: false,
                hue: 0.0,
                color: [0.0, 0.0, 0.0]
            };
            FIREWORKS_POOL_SIZE
        ];
        // Starts at 0, matching the real `cooldown: existing ? existing.cooldown : 0` -
        // the very first update always launches a rocket immediately.
        Self {
            particles,
            states,
            cooldown: 0.0,
            rng: SmallRng::new(seed),
        }
    }

    fn first_inactive(&self) -> Option<usize> {
        self.states.iter().position(|s| !s.active)
    }

    fn spawn_rocket(&mut self, frame_dt: f32) {
        let Some(slot) = self.first_inactive() else {
            return;
        };
        let gravity_px = 0.2 * frame_dt; // item.speed ?? 1
        let height_offset_px = FIREWORKS_REF_HEIGHT * 0.7 + (self.rng.next_f32() - 0.5) * 250.0;
        let vy_px = -(2.0 * gravity_px * height_offset_px).max(0.0).sqrt();
        let hue = self.rng.next_f32() * 360.0;
        let life = 60.0; // item.speed ?? 1 is not < 1, so the real `life = 60` branch applies
        self.particles[slot] = Particle {
            x: 0.5 + (self.rng.next_f32() - 0.5) * 0.8,
            y: 1.0,
            size: 1.8_f32.max(1.2) / FIREWORKS_REF_HEIGHT,
            alpha: 1.0,
        };
        self.states[slot] = FireworkState {
            vx: (self.rng.next_f32() - 0.5) / FIREWORKS_REF_WIDTH,
            vy: vy_px / FIREWORKS_REF_HEIGHT,
            gravity: gravity_px / FIREWORKS_REF_HEIGHT,
            life,
            max_life: life,
            is_rocket: true,
            active: true,
            hue,
            color: hsl_to_rgb(hue, 1.0, 0.5),
        };
    }

    fn explode(&mut self, x: f32, y: f32, rocket_hue: f32, frame_dt: f32) {
        let count = 50 + (self.rng.next_f32() * 50.0) as u32;
        let gravity_px = 0.02 * frame_dt; // item.speed ?? 1
        let gravity = gravity_px / FIREWORKS_REF_HEIGHT;
        let base_speed_px = 0.5 * 1.0_f32.max(0.2) * frame_dt * 3.5; // item.speed ?? 0.5 - explode's own, different default
        let base_life = (50.0 + self.rng.next_f32() * 25.0) * 1.0_f32.sqrt().clamp(0.7, 1.6);
        let is_dual_tone = self.rng.next_f32() < 0.4;
        let secondary_hue = if is_dual_tone {
            (rocket_hue + 60.0 + self.rng.next_f32() * 120.0).rem_euclid(360.0)
        } else {
            rocket_hue
        };

        for _ in 0..count {
            let Some(slot) = self.first_inactive() else {
                break;
            };
            let angle = self.rng.next_f32() * std::f32::consts::TAU;
            let speed_px = base_speed_px * self.rng.next_f32();
            let base_hue = if is_dual_tone && self.rng.next_f32() < 0.45 {
                secondary_hue
            } else {
                rocket_hue
            };
            let particle_hue =
                (base_hue + (self.rng.next_f32() - 0.5) * 10.0 + 360.0).rem_euclid(360.0);
            self.particles[slot] = Particle {
                x,
                y,
                size: 0.8_f32.max(0.8 + self.rng.next_f32() * 0.5) / FIREWORKS_REF_HEIGHT,
                alpha: 1.0,
            };
            self.states[slot] = FireworkState {
                vx: angle.cos() * speed_px / FIREWORKS_REF_WIDTH,
                vy: angle.sin() * speed_px / FIREWORKS_REF_HEIGHT,
                gravity,
                life: base_life,
                max_life: base_life,
                is_rocket: false,
                active: true,
                hue: particle_hue,
                color: hsl_to_rgb(particle_hue, 1.0, 0.5),
            };
        }
    }

    /// One stable sRGB color per pool slot (same ordering as `particles()`) - a dormant
    /// slot's color is meaningless since its `alpha` is already `0.0`.
    pub fn colors(&self) -> Vec<[f32; 3]> {
        self.states.iter().map(|s| s.color).collect()
    }
}

impl Effect for Fireworks {
    fn update(&mut self, dt: f32) {
        if !dt.is_finite() || dt < 0.0 {
            return;
        }
        let frame_dt = dt.min(0.1) / 0.016;

        self.cooldown -= frame_dt;
        if self.cooldown <= 0.0 {
            self.spawn_rocket(frame_dt);
            self.cooldown = 100.0 - FIREWORKS_DEFAULT_COUNT + self.rng.next_f32() * 10.0;
        }

        for i in 0..self.particles.len() {
            if !self.states[i].active {
                continue;
            }
            self.states[i].vy += self.states[i].gravity * frame_dt;
            self.particles[i].x += self.states[i].vx * frame_dt;
            self.particles[i].y += self.states[i].vy * frame_dt;
            self.states[i].life -= frame_dt;
            if !self.states[i].is_rocket {
                self.particles[i].alpha = (self.states[i].life / self.states[i].max_life).max(0.0);
            }

            if self.states[i].is_rocket && (self.states[i].vy > 0.0 || self.states[i].life <= 0.0) {
                let (x, y, hue) = (self.particles[i].x, self.particles[i].y, self.states[i].hue);
                self.states[i].active = false;
                self.particles[i].alpha = 0.0;
                self.explode(x, y, hue, frame_dt);
            } else if !self.states[i].is_rocket && self.states[i].life <= 0.0 {
                self.states[i].active = false;
                self.particles[i].alpha = 0.0;
            }
        }
    }

    fn particles(&self) -> &[Particle] {
        &self.particles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fog_drifts_horizontally_and_wraps_at_either_edge() {
        let mut fog = Fog::new(1, 11);
        fog.radii[0] = 0.05;
        fog.speeds[0] = -0.1 / 0.016; // moves left fast enough to cross in one 0.016s step
        fog.drifts[0] = 0.0;
        fog.particles[0].x = -0.04; // within r=0.05 of the left edge
        fog.update(0.016);
        assert_eq!(
            fog.particles()[0].x,
            1.05,
            "crossing the left edge wraps to the right side"
        );
    }

    #[test]
    fn fog_wraps_the_other_direction_at_the_right_edge() {
        let mut fog = Fog::new(1, 12);
        fog.radii[0] = 0.05;
        fog.speeds[0] = 0.1 / 0.016;
        fog.drifts[0] = 0.0;
        fog.particles[0].x = 1.04;
        fog.update(0.016);
        assert_eq!(fog.particles()[0].x, -0.05);
    }

    #[test]
    fn fog_clouds_are_always_white_with_varied_opacity_and_radius() {
        let fog = Fog::new(50, 33);
        for p in fog.particles() {
            assert!((0.8 * FOG_BASE_OPACITY..=1.2 * FOG_BASE_OPACITY).contains(&p.alpha));
            assert!((0.8 * FOG_BASE_RADIUS..=1.2 * FOG_BASE_RADIUS).contains(&p.size));
        }
        // no color() accessor at all - unlike Bubbles, real fog is always plain white
    }

    #[test]
    fn fog_vertical_drift_is_unbounded_matching_the_real_source() {
        let mut fog = Fog::new(1, 44);
        fog.drifts[0] = 0.2 / 1080.0;
        fog.speeds[0] = 0.0;
        let y0 = fog.particles()[0].y;
        for _ in 0..1000 {
            fog.update(0.016);
        }
        assert!(
            fog.particles()[0].y > y0,
            "vertical drift should accumulate, not wrap or clamp"
        );
    }

    #[test]
    fn fog_ignores_invalid_time_steps_and_clamps_long_pauses() {
        let mut a = Fog::new(10, 5);
        let mut b = Fog::new(10, 5);
        for dt in [f32::NAN, f32::INFINITY, -1.0] {
            a.update(dt);
        }
        a.update(10.0);
        b.update(0.1);
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!((pa.x, pa.y), (pb.x, pb.y));
        }
    }

    #[test]
    fn fog_deterministic_seed_produces_identical_starting_layout() {
        let a = Fog::new(10, 99);
        let b = Fog::new(10, 99);
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!(
                (pa.x, pa.y, pa.size, pa.alpha),
                (pb.x, pb.y, pb.size, pb.alpha)
            );
        }
    }

    #[test]
    fn grass_blades_are_evenly_spaced_slots_across_the_full_width() {
        let grass = Grass::new(4, 7);
        for p in grass.particles() {
            assert!((0.0..=1.0).contains(&p.x));
        }
        let xs: Vec<f32> = grass.particles().iter().map(|p| p.x).collect();
        // slot i covers [i/4, (i+1)/4) before any sway is applied (t=0 => angle=0 => no offset)
        for (i, x) in xs.iter().enumerate() {
            let slot_start = i as f32 / 4.0;
            let slot_end = (i as f32 + 1.0) / 4.0;
            assert!(
                (slot_start..slot_end).contains(x),
                "blade {i} at x={x} should be in slot [{slot_start}, {slot_end})"
            );
        }
    }

    #[test]
    fn grass_sways_with_the_wind_and_angle_tracks_the_lean_direction() {
        let mut grass = Grass::with_base_y(1, 3, 1.0);
        grass.wind_speeds[0] = 1.0;
        grass.wind_offsets[0] = std::f32::consts::FRAC_PI_2; // sin(t*1 + pi/2) peaks immediately at t=0
        grass.max_sways[0] = 0.05;
        let anchor_x = grass.anchors[0];

        grass.update(0.0);
        let peak_x = grass.particles()[0].x;
        assert!(
            (peak_x - anchor_x).abs() > 1e-4,
            "blade should have swayed away from its anchor at peak wind"
        );
        assert!(
            grass.angles()[0].abs() > 0.0,
            "a swayed blade must report a non-zero lean angle"
        );

        // a quarter period later (wind_speed=1 => period 2*pi), sin(t+pi/2) crosses zero.
        // dt is capped at 0.1 per `update` call, so reach the full FRAC_PI_2 by stepping.
        let mut remaining = std::f32::consts::FRAC_PI_2;
        while remaining > 0.0 {
            let step = remaining.min(0.1);
            grass.update(step);
            remaining -= step;
        }
        assert!(
            (grass.particles()[0].x - anchor_x).abs() < 1e-3,
            "blade should return near its anchor as the wind reverses"
        );
        assert!(grass.angles()[0].abs() < 1e-3);
    }

    #[test]
    fn grass_blade_height_never_changes_only_lean_does() {
        let mut grass = Grass::new(5, 21);
        let sizes_before: Vec<f32> = grass.particles().iter().map(|p| p.size).collect();
        for _ in 0..500 {
            grass.update(0.01);
        }
        let sizes_after: Vec<f32> = grass.particles().iter().map(|p| p.size).collect();
        assert_eq!(
            sizes_before, sizes_after,
            "a blade's height is fixed at construction; only x/angle animate"
        );
    }

    #[test]
    fn grass_ignores_invalid_time_steps_and_clamps_long_pauses() {
        let mut a = Grass::new(10, 6);
        let mut b = Grass::new(10, 6);
        for dt in [f32::NAN, f32::INFINITY, -1.0] {
            a.update(dt);
        }
        a.update(10.0);
        b.update(0.1);
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!((pa.x, pa.y), (pb.x, pb.y));
        }
    }

    #[test]
    fn grass_deterministic_seed_produces_identical_starting_layout() {
        let a = Grass::new(10, 61);
        let b = Grass::new(10, 61);
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!(
                (pa.x, pa.y, pa.size, pa.alpha),
                (pb.x, pb.y, pb.size, pb.alpha)
            );
        }
    }

    #[test]
    fn bubbles_rise_and_drift_at_the_source_16ms_reference_rate() {
        let mut bubbles = Bubbles::new(1, 42);
        bubbles.particles[0].x = 0.5;
        bubbles.particles[0].y = 0.5;
        bubbles.speeds[0] = 0.7 / 1080.0;
        bubbles.drifts[0] = -0.5 / 1920.0;
        bubbles.update(0.016);
        assert!((bubbles.particles()[0].y - (0.5 - 0.7 / 1080.0)).abs() < 1e-7);
        assert!((bubbles.particles()[0].x - (0.5 - 0.5 / 1920.0)).abs() < 1e-7);
    }

    #[test]
    fn bubbles_pulse_size_not_opacity_within_source_radius_bounds() {
        let mut bubbles = Bubbles::new(1, 17);
        bubbles.radii[0] = 0.02;
        bubbles.pulse_speeds[0] = 0.2; // radians per second (source uses milliseconds)
        bubbles.phases[0] = std::f32::consts::FRAC_PI_2;
        bubbles.update(0.0);
        assert!((bubbles.particles()[0].size - 0.026).abs() < 1e-7);
        bubbles.phases[0] = -std::f32::consts::FRAC_PI_2;
        bubbles.update(0.0);
        assert!((bubbles.particles()[0].size - 0.014).abs() < 1e-7);
        assert_eq!(bubbles.particles()[0].alpha, 0.2);
    }

    #[test]
    fn bubbles_wrap_only_after_the_base_radius_clears_the_top() {
        let mut bubbles = Bubbles::new(1, 73);
        bubbles.radii[0] = 0.02;
        bubbles.speeds[0] = 0.0;
        bubbles.drifts[0] = 0.0;
        let x = bubbles.particles()[0].x;
        bubbles.particles[0].y = -0.019;
        bubbles.update(0.016);
        assert_eq!(bubbles.particles()[0].y, -0.019);
        bubbles.particles[0].y = -0.021;
        bubbles.update(0.016);
        assert_eq!(bubbles.particles()[0].y, 1.02);
        assert_ne!(bubbles.particles()[0].x, x);
        assert!((0.0..=1.0).contains(&bubbles.particles()[0].x));
    }

    #[test]
    fn bubbles_keep_source_color_and_seed_through_updates_and_wraps() {
        let mut a = Bubbles::new(100, 8);
        let mut b = Bubbles::new(100, 8);
        let colors = a.colors().to_vec();
        for _ in 0..2000 {
            a.update(0.1);
            b.update(0.1);
        }
        assert_eq!(a.colors(), colors);
        assert_eq!(a.colors(), b.colors());
        assert!(colors.windows(2).any(|pair| pair[0] != pair[1]));
        for ((pa, pb), rgb) in a.particles().iter().zip(b.particles()).zip(a.colors()) {
            assert_eq!(
                (pa.x, pa.y, pa.size, pa.alpha),
                (pb.x, pb.y, pb.size, pb.alpha)
            );
            assert!((0.7 * 10.0 / 1080.0..=1.3 * 30.0 / 1080.0).contains(&pa.size));
            assert!(pa.y >= -30.0 / 1080.0 && pa.y <= 1.0 + 30.0 / 1080.0);
            assert_eq!(pa.alpha, 0.2);
            assert!(rgb.iter().all(|v| (0.4 - 1e-6..=1.0).contains(v)));
            assert!(rgb.iter().any(|v| (*v - 1.0).abs() < 1e-6));
            assert!(rgb.iter().any(|v| (*v - 0.4).abs() < 1e-6));
        }
    }

    #[test]
    fn bubbles_ignore_invalid_time_steps_and_clamp_long_pauses() {
        let mut a = Bubbles::new(10, 6);
        let mut b = Bubbles::new(10, 6);
        for dt in [f32::NAN, f32::INFINITY, -1.0] {
            a.update(dt);
        }
        a.update(10.0);
        b.update(0.1);
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!((pa.x, pa.y, pa.size), (pb.x, pb.y, pb.size));
        }
        let mut empty = Bubbles::new(0, 0);
        empty.update(0.016);
        assert!(empty.particles().is_empty());
        assert!(empty.colors().is_empty());
    }

    #[test]
    fn snow_particles_fall_and_wrap_around_the_bottom_edge() {
        let mut snow = Snow::new(50, 42);
        let start_y: Vec<f32> = snow.particles().iter().map(|p| p.y).collect();

        for _ in 0..600 {
            snow.update(1.0 / 60.0);
        }

        let moved = snow
            .particles()
            .iter()
            .zip(&start_y)
            .filter(|(p, &y0)| (p.y - y0).abs() > 0.001)
            .count();
        assert!(
            moved > 0,
            "particles should have moved after simulating several seconds"
        );
        for p in snow.particles() {
            assert!(
                (0.0..=1.0).contains(&p.y),
                "y must stay wrapped within [0,1], got {}",
                p.y
            );
            assert!(
                (0.0..=1.0).contains(&p.x),
                "x must stay wrapped within [0,1], got {}",
                p.x
            );
        }
    }

    #[test]
    fn stars_twinkle_within_their_base_alpha_bound() {
        let mut stars = Stars::new(30, 7);
        let base: Vec<f32> = stars.base_alpha.clone();

        let mut saw_variation = false;
        let mut previous: Vec<f32> = stars.particles().iter().map(|p| p.alpha).collect();
        for _ in 0..120 {
            stars.update(1.0 / 60.0);
            for (i, p) in stars.particles().iter().enumerate() {
                assert!(
                    p.alpha <= base[i] + 0.0001,
                    "twinkle must never exceed the star's base alpha"
                );
                assert!(p.alpha >= 0.0);
                if (p.alpha - previous[i]).abs() > 0.01 {
                    saw_variation = true;
                }
            }
            previous = stars.particles().iter().map(|p| p.alpha).collect();
        }
        assert!(
            saw_variation,
            "alpha should actually vary over time, not stay constant"
        );
    }

    #[test]
    fn deterministic_seed_produces_identical_starting_layout() {
        let a = Snow::new(10, 123);
        let b = Snow::new(10, 123);
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!(
                (pa.x, pa.y),
                (pb.x, pb.y),
                "same seed must produce the same initial layout"
            );
        }
    }

    #[test]
    fn rain_falls_straight_down_with_no_horizontal_drift_until_it_wraps() {
        // a drop that starts near the top can't possibly reach the bottom in one frame,
        // so its x must stay exactly fixed - unlike snow, which sways every frame
        let mut rain = Rain::new(1, 55);
        rain.particles[0].y = 0.0;
        let x0 = rain.particles()[0].x;

        rain.update(1.0 / 60.0);
        assert_eq!(
            rain.particles()[0].x,
            x0,
            "rain must not drift horizontally before wrapping, unlike snow"
        );
        assert!(rain.particles()[0].y > 0.0, "rain should have fallen");
    }

    #[test]
    fn rain_drops_reappear_above_the_top_at_a_new_random_x_when_they_clear_the_bottom() {
        let mut rain = Rain::new(30, 9);
        let start_x: Vec<f32> = rain.particles().iter().map(|p| p.x).collect();

        // run long enough that every drop has wrapped at least once
        for _ in 0..3000 {
            rain.update(1.0 / 60.0);
        }

        let moved_x = rain
            .particles()
            .iter()
            .zip(&start_x)
            .filter(|(p, &x0)| (p.x - x0).abs() > 0.001)
            .count();
        assert!(
            moved_x > 0,
            "at least some drops should have wrapped to a new random x by now"
        );
        for p in rain.particles() {
            assert!(
                (0.0..=1.0).contains(&p.x),
                "wrapped x must stay in bounds, got {}",
                p.x
            );
        }
    }

    #[test]
    fn rain_deterministic_seed_produces_identical_starting_layout() {
        let a = Rain::new(10, 321);
        let b = Rain::new(10, 321);
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!(
                (pa.x, pa.y),
                (pb.x, pb.y),
                "same seed must produce the same initial layout"
            );
        }
    }

    #[test]
    fn confetti_pieces_launch_upward_from_bottom_center_in_a_burst_on_creation() {
        let confetti = Confetti::new(40, 55);
        for (p, s) in confetti.particles().iter().zip(&confetti.states) {
            assert!(
                s.in_burst,
                "every piece should start mid-burst, not already falling"
            );
            assert!(
                (p.x - 0.5).abs() <= 35.0 / CONFETTI_REF_WIDTH + 1e-6,
                "burst origin x should be within 35px of center, got {}",
                p.x
            );
            assert!(
                p.y >= 1.0,
                "burst origin y should start at or just below the bottom edge, got {}",
                p.y
            );
            assert!(
                s.vy < 0.0,
                "a burst launched near -90deg should move upward (negative y) initially"
            );
        }
    }

    #[test]
    fn confetti_transitions_from_burst_to_falling_once_its_descent_reaches_fall_speed() {
        let mut confetti = Confetti::new(1, 7);
        confetti.states[0].vy = confetti.states[0].fall_speed - 0.0001;
        confetti.states[0].gravity = 1.0;
        confetti.states[0].drag = 1.0;
        assert!(confetti.states[0].in_burst);
        confetti.update(0.016); // frame_dt = 1.0, so vy ends comfortably past fall_speed
        assert!(
            !confetti.states[0].in_burst,
            "descent speed reaching fall_speed should end the burst phase"
        );
        assert_eq!(
            confetti.states[0].speed_y, confetti.states[0].fall_speed,
            "falling speed should lock to fall_speed on transition"
        );
    }

    #[test]
    fn confetti_bounces_off_the_left_edge_instead_of_leaving_the_screen() {
        let mut confetti = Confetti::new(1, 3);
        confetti.particles[0].x = 0.0;
        confetti.states[0].in_burst = false;
        confetti.states[0].speed_x = -0.5;
        confetti.update(0.0); // frame_dt=0 so only the edge clamp (not velocity integration) fires
        let margin = confetti.states[0].half_width + 4.0 / CONFETTI_REF_WIDTH;
        assert!(
            (confetti.particles[0].x - margin).abs() < 1e-6,
            "should clamp to the left margin, got {}",
            confetti.particles[0].x
        );
        assert!(
            confetti.states[0].speed_x > 0.0,
            "bouncing off the left edge should reverse to a positive (rightward) speed_x"
        );
    }

    #[test]
    fn confetti_bounces_off_the_right_edge_instead_of_leaving_the_screen() {
        let mut confetti = Confetti::new(1, 4);
        confetti.particles[0].x = 1.0;
        confetti.states[0].in_burst = false;
        confetti.states[0].speed_x = 0.5;
        confetti.update(0.0);
        let margin = confetti.states[0].half_width + 4.0 / CONFETTI_REF_WIDTH;
        assert!(
            (confetti.particles[0].x - (1.0 - margin)).abs() < 1e-6,
            "should clamp to the right margin, got {}",
            confetti.particles[0].x
        );
        assert!(
            confetti.states[0].speed_x < 0.0,
            "bouncing off the right edge should reverse to a negative (leftward) speed_x"
        );
    }

    #[test]
    fn confetti_respawns_above_the_top_once_a_piece_falls_off_the_bottom() {
        let mut confetti = Confetti::new(1, 5);
        confetti.particles[0].y = 1.0 + 30.0 / CONFETTI_REF_HEIGHT + 0.001;
        confetti.update(0.0); // frame_dt=0 so the check fires against this exact y, not a moved one
        assert!(
            confetti.particles[0].y < 0.0,
            "a piece clearing the bottom should respawn above the top, got y={}",
            confetti.particles[0].y
        );
        assert!(
            !confetti.states[0].in_burst,
            "a respawned piece falls from the top, it doesn't re-burst"
        );
    }

    #[test]
    fn confetti_flip_scale_always_equals_the_cosine_of_its_own_tracked_wobble_phase() {
        let mut confetti = Confetti::new(12, 13);
        for _ in 0..200 {
            confetti.update(1.0 / 60.0);
            for i in 0..confetti.wobble_phases.len() {
                let expected = confetti.wobble_phases[i].cos();
                assert!(
                    (confetti.flip_scales[i] - expected).abs() < 1e-5,
                    "flip_scales[{i}] drifted from cos(wobble_phases[{i}])"
                );
            }
        }
    }

    #[test]
    fn confetti_ignores_nonfinite_or_negative_dt() {
        let mut confetti = Confetti::new(5, 6);
        let before: Vec<(f32, f32)> = confetti.particles().iter().map(|p| (p.x, p.y)).collect();
        confetti.update(f32::NAN);
        confetti.update(f32::INFINITY);
        confetti.update(-1.0);
        let after: Vec<(f32, f32)> = confetti.particles().iter().map(|p| (p.x, p.y)).collect();
        assert_eq!(
            before, after,
            "invalid dt must be a no-op, matching every other effect's dt guard"
        );
    }

    #[test]
    fn confetti_deterministic_seed_produces_identical_starting_layout() {
        let a = Confetti::new(20, 321);
        let b = Confetti::new(20, 321);
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!(
                (pa.x, pa.y),
                (pb.x, pb.y),
                "same seed must produce the same initial layout"
            );
        }
        assert_eq!(a.colors(), b.colors());
        assert_eq!(a.rotations(), b.rotations());
    }

    #[test]
    fn confetti_includes_both_circle_and_rect_shaped_pieces_over_enough_samples() {
        // Not a probability test - just confirms both branches of the real source's
        // circle/strip/rect selection are actually reachable, not dead code.
        let confetti = Confetti::new(80, 42);
        let circles = (0..80).filter(|&i| confetti.is_circle(i)).count();
        assert!(
            circles > 0,
            "expected at least one circle-shaped piece among 80"
        );
        assert!(
            circles < 80,
            "expected at least one non-circle piece among 80"
        );
    }

    #[test]
    fn hsl_to_rgb_matches_known_css_values() {
        let within = |a: f32, b: f32| (a - b).abs() < 1e-4;
        let close =
            |got: [f32; 3], want: [f32; 3]| got.iter().zip(want).all(|(&g, w)| within(g, w));
        assert!(
            close(hsl_to_rgb(0.0, 1.0, 0.5), [1.0, 0.0, 0.0]),
            "0deg full saturation should be pure red, got {:?}",
            hsl_to_rgb(0.0, 1.0, 0.5)
        );
        assert!(
            close(hsl_to_rgb(120.0, 1.0, 0.5), [0.0, 1.0, 0.0]),
            "120deg should be pure green"
        );
        assert!(
            close(hsl_to_rgb(240.0, 1.0, 0.5), [0.0, 0.0, 1.0]),
            "240deg should be pure blue"
        );
        assert!(
            close(hsl_to_rgb(0.0, 0.0, 1.0), [1.0, 1.0, 1.0]),
            "zero saturation at l=1 should be white regardless of hue"
        );
        assert!(
            close(hsl_to_rgb(0.0, 0.0, 0.0), [0.0, 0.0, 0.0]),
            "zero saturation at l=0 should be black"
        );
    }

    #[test]
    fn fireworks_launches_a_rocket_immediately_on_the_first_update() {
        let mut fw = Fireworks::new(1);
        fw.update(0.016); // frame_dt = 1.0, matching the real cooldown=0 "launch right away" behavior
        let rocket = (0..fw.particles.len())
            .find(|&i| fw.states[i].active)
            .expect("the very first update should launch a rocket into some pool slot");
        assert!(fw.states[rocket].is_rocket);
        assert!(
            (fw.particles[rocket].y - 1.0).abs() < 0.05,
            "a rocket should launch from near the bottom edge, got y={}",
            fw.particles[rocket].y
        );
        assert!(
            fw.states[rocket].vy < 0.0,
            "a freshly launched rocket should move upward (negative y) initially"
        );
        assert_eq!(fw.particles[rocket].alpha, 1.0);
    }

    #[test]
    fn fireworks_rocket_explodes_into_burst_particles_once_it_reaches_apex() {
        let mut fw = Fireworks::new(2);
        fw.update(0.016);
        let rocket = (0..fw.particles.len())
            .find(|&i| fw.states[i].active)
            .expect("a rocket should have launched");

        // Force the rocket to its apex (vy crossing from negative to positive) so the next
        // update deterministically triggers `explode`, without depending on how many real
        // frames the randomized launch velocity would actually take to arc over.
        fw.states[rocket].vy = 0.0001;
        fw.update(0.016);

        // The exploded slot itself is immediately eligible for reuse as the explosion's
        // own first burst particle (`explode`'s `first_inactive` scan will find it), so
        // the real check is "no longer a rocket" rather than "inactive" - reuse is correct
        // behavior, not a bug, and asserting literal inactivity would be a false negative.
        assert!(
            !fw.states[rocket].is_rocket,
            "the rocket slot should no longer be flagged as a rocket once it explodes"
        );
        let burst_count = (0..fw.particles.len())
            .filter(|&i| fw.states[i].active && !fw.states[i].is_rocket)
            .count();
        assert!(
            burst_count >= 50,
            "an explosion should create at least 50 burst particles, got {burst_count}"
        );
        for i in 0..fw.particles.len() {
            if fw.states[i].active && !fw.states[i].is_rocket {
                // Nearly 1.0 rather than exactly: a burst particle landing in a pool slot
                // *after* the exploded rocket's own index gets one extra physics step this
                // same frame (the forward particle-pool scan reaches it before the frame
                // ends), fading it very slightly - same harmless same-frame-reuse timing
                // as the exploded slot itself being eligible for immediate reuse above.
                assert!(
                    fw.particles[i].alpha > 0.9,
                    "a freshly exploded burst particle should start near-fully opaque, got {}",
                    fw.particles[i].alpha
                );
            }
        }
    }

    #[test]
    fn fireworks_burst_particles_fade_out_and_deactivate_as_life_runs_down() {
        let mut fw = Fireworks::new(3);
        fw.cooldown = f32::MAX; // suppress any further rocket launches during this test
        let slot = 0;
        fw.states[slot] = FireworkState {
            vx: 0.0,
            vy: 0.0,
            gravity: 0.0,
            life: 1.0,
            max_life: 10.0,
            is_rocket: false,
            active: true,
            hue: 0.0,
            color: [1.0, 1.0, 1.0],
        };
        fw.particles[slot] = Particle {
            x: 0.5,
            y: 0.5,
            size: 0.01,
            alpha: 1.0,
        };

        fw.update(0.016); // frame_dt=1.0, life: 1.0 -> 0.0, alpha should drop to 0 and deactivate
        assert_eq!(
            fw.particles[slot].alpha, 0.0,
            "life reaching zero should fade alpha fully"
        );
        assert!(
            !fw.states[slot].active,
            "a burst particle whose life has run out should deactivate"
        );
    }

    #[test]
    fn fireworks_ignores_nonfinite_or_negative_dt() {
        let mut fw = Fireworks::new(4);
        fw.update(0.016);
        let before: Vec<(f32, f32, f32)> =
            fw.particles().iter().map(|p| (p.x, p.y, p.alpha)).collect();
        fw.update(f32::NAN);
        fw.update(f32::INFINITY);
        fw.update(-1.0);
        let after: Vec<(f32, f32, f32)> =
            fw.particles().iter().map(|p| (p.x, p.y, p.alpha)).collect();
        assert_eq!(
            before, after,
            "invalid dt must be a no-op, matching every other effect's dt guard"
        );
    }

    #[test]
    fn fireworks_deterministic_seed_produces_identical_behavior() {
        let mut a = Fireworks::new(99);
        let mut b = Fireworks::new(99);
        for _ in 0..50 {
            a.update(1.0 / 60.0);
            b.update(1.0 / 60.0);
        }
        for (pa, pb) in a.particles().iter().zip(b.particles()) {
            assert_eq!(
                (pa.x, pa.y, pa.alpha),
                (pb.x, pb.y, pb.alpha),
                "same seed must produce identical behavior"
            );
        }
        assert_eq!(a.colors(), b.colors());
    }
}
