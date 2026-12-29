//! Working out where a device is fixed to the headset.
//!
//! For every pair `headset = space * device * mount`.  This goes in two steps.
//!
//! **A start** ([`start`]), when nothing is known: rotations and shifts come
//! apart, as `mount.rotation = device⁻¹ * space⁻¹ * headset` depends on the
//! rotation of `space` alone.  Both rooms know which way is down, so that is a
//! turn about the vertical and a degree or two of tilt.  All turns are tried
//! for the one at which every pair agrees on the mount, turn and tilt are
//! refined, and the shifts are a linear least-squares problem.
//!
//! **The rest** ([`Problem`]) takes everything into account at once, by
//! Gauss-Newton steps.  A headset that tracks itself drifts by centimetres
//! within half a minute, and with one space for all pairs that ends up in the
//! mount.  So the pairs are cut into short stretches, each with a space of its
//! own; only the mount and the delay between the two systems are common to all.
//! A stretch's space is eliminated as soon as the stretch is summed up, so
//! this stays a system of 7 equations.  Pairs far off the rest count less and
//! less.
//!
//! The same sums tell how well the mount is known.  That, and nothing else,
//! decides whether the user has moved enough.

use glam::{DMat3, DQuat, DVec3};

use super::linear::{inverse, solve as solve_linear, Matrix};
use super::track::MAX_DELAY;
use super::{angle_between, Coverage, Known, Mounting, Movement, Pair, Rigid};

/// Nothing that is fixed to a headset is further from it than this.
pub const MAX_MOUNT_METRES: f64 = 0.5;
/// Fewer pairs than this say nothing.
pub(super) const FEWEST_PAIRS: usize = 40;
/// Largest error that may be left (root mean square).  With more than that the
/// device isn't fixed to the headset.  Anything better is of use, as it gets
/// better from there.
const MAX_ERROR_METRES: f64 = 0.06;
const MAX_ERROR_DEGREES: f64 = 8.0;
/// The mount has to be known this well (one standard deviation).
const MOST_UNSURE_METRES: f64 = 0.03;
const MOST_UNSURE_DEGREES: f64 = 4.0;
/// How well the pairs have to pin down the mount for a start: 0 when they all
/// turn about one axis, 1 for every rotation there is.
const LEAST_VARIETY: f64 = 0.002;
/// This many pairs are enough for trying all turns.
const SCANNED: usize = 100;

/// What the pairs say.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    /// How the device is fixed, and how sure that is.
    pub known: Known,
    /// How far the pairs are off, in millimetres (root mean square).
    pub error_mm: f64,
    /// The same for their rotation, in degrees.
    pub error_degrees: f64,
    /// Pairs that were used.
    pub used: usize,
    /// Pairs there were.
    pub total: usize,
}

/// Why the pairs say nothing, in words for the user.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum Refusal {
    /// There are too few pairs.
    #[error("The headset and the device weren't tracked together for long enough.")]
    TooFewPairs,
    /// The head didn't move enough.
    #[error("There was too little movement. {}", needed(.0))]
    TooLittleMovement(Vec<Movement>),
    /// The device would be too far from the headset.
    #[error("The device would be {0:.2} m away from the headset. It has to be fixed to the headset.")]
    TooFarAway(f64),
    /// What is left of the error is too large.
    #[error(
        "The two don't move together: they are off by {millimetres:.0} mm and {degrees:.1}°. \
         Fix the device to the headset so that it can't move."
    )]
    DoesNotFit {
        /// The error in millimetres.
        millimetres: f64,
        /// The error in degrees.
        degrees: f64,
    },
    /// The arithmetic has no answer.
    #[error("The movements couldn't be worked out yet. Keep moving.")]
    NoAnswer,
}

/// What to do for the movements that are missing.
fn needed(missing: &[Movement]) -> &'static str {
    match missing {
        [Movement::Turn] => "Turn your head further to both sides.",
        [Movement::LookUpAndDown] => "Look further up and down.",
        [Movement::Tilt] => "Tilt your head further to both sides.",
        _ => "Turn your head, look up and down, and tilt it to both sides.",
    }
}

/// Work out how the device is fixed.  `known` is what was found before, if
/// anything was: the pairs only have to tell what is different.
pub fn solve(pairs: &[Pair], known: Option<&Mounting>) -> Result<Fit, Refusal> {
    let mut used = pairs.to_vec();
    used.retain(|pair| pair.headset.is_finite() && pair.device.place.is_finite());
    if used.len() < FEWEST_PAIRS {
        return Err(Refusal::TooFewPairs);
    }
    let from = match known {
        Some(known) => *known,
        None if variety(&used) < LEAST_VARIETY => return Err(Refusal::TooLittleMovement(missing(&used))),
        None => Mounting { mount: start(&used).ok_or(Refusal::NoAnswer)?, delay: 0.0 },
    };
    let fit = Problem::new(&used, from, known.is_some()).solve().ok_or(Refusal::NoAnswer)?;
    let fit = Fit { total: pairs.len(), ..fit };
    // The error first: with a loose device nothing else means anything.
    if fit.error_mm > MAX_ERROR_METRES * 1000.0 || fit.error_degrees > MAX_ERROR_DEGREES {
        return Err(Refusal::DoesNotFit { millimetres: fit.error_mm, degrees: fit.error_degrees });
    }
    if fit.known.unsure_mm > MOST_UNSURE_METRES * 1000.0 || fit.known.unsure_degrees > MOST_UNSURE_DEGREES {
        return Err(Refusal::TooLittleMovement(missing(&used)));
    }
    let away = fit.known.mounting.mount.translation.length();
    if away > MAX_MOUNT_METRES {
        return Err(Refusal::TooFarAway(away));
    }
    Ok(fit)
}

/// How badly a mounting explains the pairs: the root mean square of their
/// errors, in usual ones, without the worst tenth.  A slip shows in the few
/// pairs from when the head nods, so the middle one wouldn't tell.  Only good
/// for comparing mountings by the same pairs.
pub(super) fn misfit(pairs: &[Pair], mounting: Mounting) -> f64 {
    let mut sizes: Vec<f64> = Problem::new(pairs, mounting, true).residuals().map(|residual| residual.size()).collect();
    sizes.sort_by(f64::total_cmp);
    sizes.truncate((sizes.len() * 9).div_ceil(10));
    let squares: f64 = sizes.iter().map(|size| size * size).sum();
    // Below this it is all chance.
    (squares / sizes.len().max(1) as f64).sqrt().max(0.2)
}

/// The movements the pairs lack.
fn missing(pairs: &[Pair]) -> Vec<Movement> {
    let mut coverage = Coverage::default();
    pairs.iter().for_each(|pair| coverage.add(pair.headset.rotation));
    coverage.missing()
}

/// A stretch is no longer than this, in seconds, and has no longer gaps than
/// that.  Shorter ones say less, longer ones drift.
const STRETCH: f64 = 2.0;
const PAUSE: f64 = 1.0;
/// With fewer pairs a stretch says nothing beyond its own space.
const SHORTEST_STRETCH: usize = 5;
/// The usual error of a pair, and how fast it grows while the head turns: at
/// this rate, in radians a second, it is twice that.
const USUAL_METRES: f64 = 0.004;
const USUAL_RADIANS: f64 = 0.006;
const FAST_SPIN: f64 = 2.0;
/// Pairs that are off by more than this many times the middle one count less
/// and less.
const OUTLIER: f64 = 2.5;
/// The two rooms aren't tilted against each other by much more than this.
const LEVEL_RADIANS: f64 = 0.035;
/// Longer delays than this are unusual, in seconds.
const USUAL_DELAY: f64 = 0.03;
/// How far a mount may be off that is only guessed: a device is somewhere
/// within a hand's breadth of the headset's middle.
const GUESSED_METRES: f64 = 0.15;
const GUESSED_RADIANS: f64 = 1.0;
/// And one that was worked out before.
const KNOWN_METRES: f64 = 0.05;
const KNOWN_RADIANS: f64 = 0.09;
/// Pairs that follow one another err alike, so only one of so many counts for
/// how well the mount is known.
const ALIKE: f64 = 10.0;
/// So many steps, and when it is good enough.
const STEPS: usize = 25;
const SMALL_STEP: f64 = 1e-5;

/// What is common to all pairs: the mount's rotation (3) and place (3), and
/// the delay.
const COMMON: usize = 7;
/// What each stretch has of its own: its space's rotation (3) and place (3).
const OWN: usize = 6;

/// Everything there is to work out.
struct Problem<'a> {
    stretches: Vec<Stretch<'a>>,
    now: Mounting,
    /// What was there before the pairs, and how far that may be off.
    before: Rigid,
    before_metres: f64,
    before_radians: f64,
    /// How much larger the errors are than usual.  What is far off is so by
    /// comparison with the others.
    scale: f64,
}

/// Pairs that follow one another closely, with a space of their own.
struct Stretch<'a> {
    pairs: &'a [Pair],
    space: Rigid,
}

/// How far a pair is off, and what each unknown does to that.
struct Residual {
    /// Radians, then metres, both in the headset's space.
    off: [DVec3; 2],
    /// For each unknown: how it turns the headset, and how it shifts it.
    common: [[DVec3; 2]; COMMON],
    own: [[DVec3; 2]; OWN],
    /// From 1 when it fits to 0 when it is far off.
    trust: f64,
    /// How much the rotation and the place count.
    weights: [f64; 2],
}

/// The sums of one stretch, or of all.
struct Sums {
    common: Matrix<COMMON, COMMON>,
    right: [f64; COMMON],
}

impl<'a> Problem<'a> {
    fn new(pairs: &'a [Pair], from: Mounting, is_known: bool) -> Self {
        let stretches = cut(pairs).into_iter().map(|pairs| Stretch { pairs, space: space_of(pairs, &from) }).collect();
        let (before_metres, before_radians) = if is_known { (KNOWN_METRES, KNOWN_RADIANS) } else { (GUESSED_METRES, GUESSED_RADIANS) };
        // Where a guess has the device isn't worth holding on to.
        let place = if is_known { from.mount.translation } else { DVec3::ZERO };
        let mut problem = Self { stretches, now: from, before: Rigid::new(from.mount.rotation, place), before_metres, before_radians, scale: 1.0 };
        problem.rescale();
        problem
    }

    /// Every pair with how far it is off.
    fn residuals(&self) -> impl Iterator<Item = Residual> + '_ {
        self.stretches.iter().flat_map(|stretch| stretch.pairs.iter().map(|pair| self.residual(stretch, pair)))
    }

    fn residual(&self, stretch: &Stretch<'_>, pair: &Pair) -> Residual {
        Residual::new(pair, &stretch.space, stretch.middle(), &self.now, self.scale)
    }

    fn rescale(&mut self) {
        self.scale = median(self.residuals().map(|residual| residual.size())).max(1.0);
    }

    fn solve(mut self) -> Option<Fit> {
        if self.stretches.is_empty() {
            return None;
        }
        for _ in 0..STEPS {
            if self.step()? < SMALL_STEP {
                break;
            }
        }
        let sums = self.sums(|_, _| ())?;
        let covariance = inverse(sums.common)?;
        let (mut degrees, mut metres, mut used, mut total) = (0.0, 0.0, 0u32, 0usize);
        for residual in self.residuals() {
            total += 1;
            // Half of what it would count if it fitted.
            if residual.trust >= 0.5 {
                used += 1;
                degrees += residual.off[0].length().to_degrees().powi(2);
                metres += residual.off[1].length_squared();
            }
        }
        let count = f64::from(used).max(1.0);
        let (error_degrees, error_metres) = ((degrees / count).sqrt(), (metres / count).sqrt());
        // The sums reckon with the usual error; this is how large it was.
        let worse = (error_metres / USUAL_METRES).max(error_degrees.to_radians() / USUAL_RADIANS).max(1.0);
        let unsure = |first: usize| (0..3).map(|i| covariance[first + i][first + i]).fold(0.0, f64::max).max(0.0).sqrt() * ALIKE.sqrt() * worse;
        let fit = Fit {
            known: Known { mounting: self.now, unsure_mm: unsure(3) * 1000.0, unsure_degrees: unsure(0).to_degrees() },
            error_mm: error_metres * 1000.0,
            error_degrees,
            used: used as usize,
            total,
        };
        (self.now.mount.is_finite() && [fit.error_mm, fit.error_degrees, fit.known.unsure_mm, fit.known.unsure_degrees].iter().all(|n| n.is_finite())).then_some(fit)
    }

    /// One Gauss-Newton step.  Returns how large it was.
    fn step(&mut self) -> Option<f64> {
        let mut own = Vec::with_capacity(self.stretches.len());
        let sums = self.sums(|known, linked| own.push((known, linked)))?;
        let common = solve_linear(sums.common, sums.right.map(|value| [value]))?.map(|[value]| value);
        let vector = |at: usize| DVec3::new(common[at], common[at + 1], common[at + 2]);
        let (turn, shift) = (vector(0), vector(3));
        for (stretch, (known, linked)) in self.stretches.iter_mut().zip(own) {
            // What is left for the space once the rest is known.
            let mut own = known;
            for (own, linked) in own.iter_mut().zip(&linked) {
                *own -= linked.iter().zip(&common).map(|(linked, common)| linked * common).sum::<f64>();
            }
            let turn = DQuat::from_scaled_axis(DVec3::new(own[0], own[1], own[2]));
            let middle = stretch.middle();
            let moved = turn * (stretch.space.translation - middle) + middle + DVec3::new(own[3], own[4], own[5]);
            stretch.space = Rigid::new((turn * stretch.space.rotation).normalize(), moved);
        }
        let mount = &mut self.now.mount;
        *mount = Rigid::new((mount.rotation * DQuat::from_scaled_axis(turn)).normalize(), mount.translation + shift);
        self.now.delay = (self.now.delay + common[6]).clamp(-MAX_DELAY, MAX_DELAY);
        self.rescale();
        let size = turn.length() + shift.length() + common[6].abs();
        size.is_finite().then_some(size)
    }

    /// Sum up every stretch, with its own unknowns eliminated.  `keep` gets
    /// what is needed to work those out afterwards: what they are without the
    /// common ones, and what each of those does to them.
    fn sums(&self, mut keep: impl FnMut([f64; OWN], Matrix<OWN, COMMON>)) -> Option<Sums> {
        let mut all = self.prior();
        for stretch in &self.stretches {
            let (mut own, mut linked, mut right) = stretch.level();
            for pair in stretch.pairs {
                let r = self.residual(stretch, pair);
                for kind in 0..2 {
                    let weight = r.weights[kind];
                    for i in 0..COMMON {
                        let one = r.common[i][kind] * weight;
                        all.right[i] += one.dot(r.off[kind]);
                        (0..COMMON).for_each(|j| all.common[i][j] += one.dot(r.common[j][kind]));
                    }
                    for i in 0..OWN {
                        let one = r.own[i][kind] * weight;
                        right[i] += one.dot(r.off[kind]);
                        (0..OWN).for_each(|j| own[i][j] += one.dot(r.own[j][kind]));
                        (0..COMMON).for_each(|j| linked[i][j] += one.dot(r.common[j][kind]));
                    }
                }
            }
            let shares = solve_linear(own, linked)?;
            let known = solve_linear(own, right.map(|value| [value]))?.map(|[value]| value);
            for i in 0..COMMON {
                all.right[i] -= (0..OWN).map(|k| linked[k][i] * known[k]).sum::<f64>();
                for j in 0..COMMON {
                    all.common[i][j] -= (0..OWN).map(|k| linked[k][i] * shares[k][j]).sum::<f64>();
                }
            }
            keep(known, shares);
        }
        Some(all)
    }

    /// What is known before looking at any pair.
    fn prior(&self) -> Sums {
        let mut sums = Sums { common: [[0.0; COMMON]; COMMON], right: [0.0; COMMON] };
        let back = scaled_axis(self.now.mount.rotation.conjugate() * self.before.rotation);
        let shift = self.before.translation - self.now.mount.translation;
        for i in 0..3 {
            for (at, off, usual) in [(i, back[i], self.before_radians), (i + 3, shift[i], self.before_metres)] {
                sums.common[at][at] = usual.powi(-2);
                sums.right[at] = off * usual.powi(-2);
            }
        }
        sums.common[6][6] = USUAL_DELAY.powi(-2);
        sums.right[6] = -self.now.delay * USUAL_DELAY.powi(-2);
        sums
    }
}

impl Stretch<'_> {
    /// About where the headset was.  A space is turned about this place.
    fn middle(&self) -> DVec3 {
        self.pairs[self.pairs.len() / 2].headset.translation
    }

    /// The sums of a stretch without pairs: both rooms are about level.
    fn level(&self) -> (Matrix<OWN, OWN>, Matrix<OWN, COMMON>, [f64; OWN]) {
        let mut own = [[0.0; OWN]; OWN];
        let mut right = [0.0; OWN];
        // The turn that would bring its vertical back upright.
        let back = (self.space.rotation * DVec3::Y).cross(DVec3::Y);
        for i in [0, 2] {
            own[i][i] = LEVEL_RADIANS.powi(-2);
            right[i] = back[i] * LEVEL_RADIANS.powi(-2);
        }
        (own, [[0.0; COMMON]; OWN], right)
    }
}

impl Residual {
    fn new(pair: &Pair, space: &Rigid, middle: DVec3, now: &Mounting, scale: f64) -> Self {
        let device = pair.device_with(now.delay);
        let here = *space * device * now.mount;
        let off = [scaled_axis(pair.headset.rotation * here.rotation.conjugate()), pair.headset.translation - here.translation];
        let axes = [DVec3::X, DVec3::Y, DVec3::Z];
        let (none, by_device) = (DVec3::ZERO, space.rotation * device.rotation);
        // Later, the device has turned and moved on.
        let turned = space.rotation * pair.device.spin;
        let moved = space.rotation * (pair.device.spin.cross(device.rotation * now.mount.translation) + pair.device.velocity);
        let mut common = [[none; 2]; COMMON];
        let mut own = [[none; 2]; OWN];
        for (i, axis) in axes.into_iter().enumerate() {
            common[i] = [here.rotation * axis, none];
            common[i + 3] = [none, by_device * axis];
            // Turning a space shifts what is away from its middle.
            own[i] = [axis, axis.cross(here.translation - middle)];
            own[i + 3] = [none, axis];
        }
        common[6] = [turned, moved];
        let slow = 1.0 / (1.0 + (pair.spin / FAST_SPIN).powi(2));
        let mut residual = Self { off, common, own, trust: 1.0, weights: [0.0; 2] };
        let far = residual.size() / (scale * OUTLIER);
        residual.trust = 1.0 / (1.0 + far * far);
        residual.weights = [USUAL_RADIANS, USUAL_METRES].map(|usual| slow * residual.trust * usual.powi(-2));
        residual
    }

    /// How far it is off, in usual errors.
    fn size(&self) -> f64 {
        (self.off[0].length() / USUAL_RADIANS).max(self.off[1].length() / USUAL_METRES)
    }
}

/// The pairs in stretches.  Where one of the two jumped, a new one begins: the
/// headset has found its room again.
fn cut(pairs: &[Pair]) -> Vec<&[Pair]> {
    let mut stretches = Vec::new();
    let mut first = 0;
    for next in 1..=pairs.len() {
        let ends = pairs.get(next).is_none_or(|pair| {
            let (begin, last) = (&pairs[first], &pairs[next - 1]);
            pair.at.diff_secs(begin.at) > STRETCH || !(0.0..PAUSE).contains(&pair.at.diff_secs(last.at)) || jumped(last, pair)
        });
        if ends {
            if next - first >= SHORTEST_STRETCH {
                stretches.push(&pairs[first..next]);
            }
            first = next;
        }
    }
    stretches
}

/// Whether one of the two moved much further than the other from one pair to
/// the next.  Fixed to each other, they turn by the same angle, and the turn
/// is all by which their ways may differ.
fn jumped(before: &Pair, after: &Pair) -> bool {
    let (its_angle, its_way) = before.headset.apart(&after.headset);
    let (angle, way) = before.device.place.apart(&after.device.place);
    (its_angle - angle).abs() > 0.1 || (its_way - way).abs() > 0.04 + MAX_MOUNT_METRES * its_angle.max(angle)
}

/// The space by which most of the pairs fit a mounting.
fn space_of(pairs: &[Pair], mounting: &Mounting) -> Rigid {
    let guess = |pair: &Pair| pair.headset.rotation * (pair.device_with(mounting.delay).rotation * mounting.mount.rotation).conjugate();
    let rotation = mean(&pairs.iter().map(guess).collect::<Vec<_>>());
    let place = |pair: &Pair| pair.headset.translation - rotation * (pair.device_with(mounting.delay) * mounting.mount).translation;
    let middle = |axis: usize| median(pairs.iter().map(|pair| place(pair)[axis]));
    Rigid::new(rotation, DVec3::new(middle(0), middle(1), middle(2)))
}

/// Where the headset is as seen from the device, about, by pairs of which
/// nothing is known.
fn start(pairs: &[Pair]) -> Option<Rigid> {
    let mut turn = scan(pairs);
    let (space, mut rotation) = refine(pairs, &mut turn);
    // Each stretch by itself: over all of them a headset has drifted.
    let guesses: Vec<DVec3> = cut(pairs).into_iter().filter(|stretch| variety(stretch) > LEAST_VARIETY).filter_map(|stretch| shift(stretch, space)).collect();
    let place = if guesses.is_empty() {
        shift(pairs, space)?
    } else {
        let middle = |axis: usize| median(guesses.iter().map(|guess| guess[axis]));
        DVec3::new(middle(0), middle(1), middle(2))
    };
    if !rotation.is_finite() {
        rotation = DQuat::IDENTITY;
    }
    // A guess that is further than anything can be is no help.
    let mount = Rigid::new(rotation, place.clamp_length_max(MAX_MOUNT_METRES));
    mount.is_finite().then_some(mount)
}

/// The rotation as an axis with the angle as its length, the short way round.
fn scaled_axis(rotation: DQuat) -> DVec3 {
    let rotation = if rotation.w < 0.0 { -rotation } else { rotation };
    rotation.to_scaled_axis()
}

/// A turn about the vertical, and a small tilt after it, in radians.
type Turn = [f64; 3];

fn rotation_of([yaw, pitch, roll]: Turn) -> DQuat {
    DQuat::from_rotation_y(yaw) * DQuat::from_rotation_x(pitch) * DQuat::from_rotation_z(roll)
}

/// The turn about the vertical, to a degree, at which the pairs agree best.
fn scan(pairs: &[Pair]) -> Turn {
    let some: Vec<Pair> = pairs.iter().step_by(pairs.len().div_ceil(SCANNED).max(1)).copied().collect();
    let turns = (0..360).map(|degree| [f64::from(degree).to_radians(), 0.0, 0.0]);
    let tried = turns.map(|turn| (spread(&some, rotation_of(turn)).0, turn));
    tried.min_by(|a, b| a.0.total_cmp(&b.0)).map_or([0.0; 3], |(_, turn)| turn)
}

/// Refine turn and tilt by small steps.  Returns the rotations of the space
/// and of the mount.
fn refine(pairs: &[Pair], turn: &mut Turn) -> (DQuat, DQuat) {
    let (mut least, mut mount) = spread(pairs, rotation_of(*turn));
    let mut step = f64::to_radians(3.0);
    for _ in 0..80 {
        if step < 1e-6 {
            break;
        }
        let mut better = false;
        for axis in 0..3 {
            for way in [-step, step] {
                let mut trial = *turn;
                trial[axis] += way;
                let (error, its_mount) = spread(pairs, rotation_of(trial));
                if error < least {
                    (least, mount, *turn, better) = (error, its_mount, trial, true);
                }
            }
        }
        if !better {
            step *= 0.5;
        }
    }
    (rotation_of(*turn), mount)
}

/// How much the pairs disagree about the mount's rotation for this rotation of
/// the space, and their mean.
fn spread(pairs: &[Pair], space: DQuat) -> (f64, DQuat) {
    let back = space.conjugate();
    let guesses: Vec<DQuat> = pairs.iter().map(|pair| pair.device.place.rotation.conjugate() * back * pair.headset.rotation).collect();
    let mean = mean(&guesses);
    let sum: f64 = guesses.iter().map(|guess| angle_between(*guess, mean).powi(2)).sum();
    (sum / guesses.len().max(1) as f64, mean)
}

/// The mean of rotations that are close to one another.
fn mean(rotations: &[DQuat]) -> DQuat {
    // Twice, so that the first one's choice of sign can't skew it.
    (0..2).fold(rotations.first().copied().unwrap_or(DQuat::IDENTITY), |near, _| {
        let none = DQuat::from_xyzw(0.0, 0.0, 0.0, 0.0);
        let sum = rotations.iter().fold(none, |sum, q| if q.dot(near) < 0.0 { sum - *q } else { sum + *q });
        if sum.length_squared() > 1e-12 {
            sum.normalize()
        } else {
            near
        }
    })
}

/// The place of the mount by least squares, once the rotation of the space is
/// known: for every pair `turn * mount + space = place`, where `turn` is the
/// device's rotation in the headset's space.
fn shift(pairs: &[Pair], space: DQuat) -> Option<DVec3> {
    let count = pairs.len() as f64;
    let (mut turns, mut places, mut turned) = (DMat3::ZERO, DVec3::ZERO, DVec3::ZERO);
    for pair in pairs {
        let turn = DMat3::from_quat((space * pair.device.place.rotation).normalize());
        let place = pair.headset.translation - space * pair.device.place.translation;
        turns += turn;
        places += place;
        turned += turn.transpose() * place;
    }
    let (turns, places, turned) = (turns * (1.0 / count), places / count, turned / count);
    let known = DMat3::IDENTITY - turns.transpose() * turns;
    let size = known.determinant().abs();
    (size.is_finite() && size > 1e-9).then(|| known.inverse() * (turned - turns.transpose() * places))
}

/// How well the pairs pin down the mount's place: the weakest direction of
/// what they say about it.
fn variety(pairs: &[Pair]) -> f64 {
    let sum = pairs.iter().fold(DMat3::ZERO, |sum, pair| sum + DMat3::from_quat(pair.device.place.rotation));
    let mean = sum * (1.0 / pairs.len().max(1) as f64);
    (1.0 - largest_eigenvalue(mean.transpose() * mean)).max(0.0)
}

/// The largest eigenvalue of a symmetric matrix, in closed form.
fn largest_eigenvalue(m: DMat3) -> f64 {
    let third = (m.x_axis.x + m.y_axis.y + m.z_axis.z) / 3.0;
    let rest = m - DMat3::IDENTITY * third;
    let size = ((rest.x_axis.length_squared() + rest.y_axis.length_squared() + rest.z_axis.length_squared()) / 6.0).sqrt();
    if size < 1e-15 {
        return third;
    }
    let half = ((rest * (1.0 / size)).determinant() / 2.0).clamp(-1.0, 1.0);
    third + 2.0 * size * (half.acos() / 3.0).cos()
}

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut values: Vec<f64> = values.collect();
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::super::testing::{turned, Random, Watched};
    use super::*;

    /// Half a minute, as many pairs as the learner keeps.
    fn pairs(watched: &mut Watched) -> Vec<Pair> {
        watched.pairs(10.0, 40.0, 0.05)
    }

    #[track_caller]
    fn assert_found(watched: &mut Watched, degrees: f64, millimetres: f64) -> Fit {
        let fit = solve(&pairs(watched), None).unwrap();
        let (angle, distance) = fit.known.mounting.mount.apart(&watched.mount);
        let (angle, distance) = (angle.to_degrees(), distance * 1000.0);
        assert!(angle < degrees && distance < millimetres, "{angle:.3}° {distance:.2} mm: {fit:?}");
        // The next pairs are made with it, and the rest is found then.
        assert!((fit.known.mounting.delay - watched.delay).abs() < 0.015, "{fit:?}");
        fit
    }

    #[test]
    fn without_errors_the_answer_is_exact() {
        let fit = assert_found(&mut Watched::new(1), 0.05, 0.5);
        assert!(fit.error_mm < 0.3 && fit.error_degrees < 0.03, "{fit:?}");
    }

    #[test]
    fn a_drifting_headset_and_different_clocks_dont_end_up_in_the_mount() {
        for seed in 0..5 {
            let fit = assert_found(&mut Watched::real(seed), 0.4, 5.0);
            assert!((1.0..8.0).contains(&fit.error_mm), "it says how noisy it was: {fit:?}");
        }
        for delay in [-0.05, 0.05] {
            assert_found(&mut Watched { delay, ..Watched::real(6) }, 0.4, 5.0);
        }
    }

    #[test]
    fn a_device_mounted_any_way_round_is_found() {
        let mount = Rigid::new(turned(35.0, 80.0, -15.0), DVec3::new(-0.02, -0.045, 0.07));
        let space = Rigid::new(turned(-63.0, -0.5, 0.4), DVec3::new(-0.7, 0.05, 1.9));
        assert_found(&mut Watched { mount, space, ..Watched::real(3) }, 0.4, 5.0);
    }

    #[test]
    fn a_headset_that_found_its_room_again_is_no_harm() {
        let mut watched = Watched::real(4);
        let mut pairs = pairs(&mut watched);
        let half = pairs.len() / 2;
        let elsewhere = Rigid::new(turned(70.0, 0.0, 0.0), DVec3::new(0.7, 0.1, -0.4));
        pairs[half..].iter_mut().for_each(|pair| pair.headset = elsewhere * pair.headset);
        let known = Mounting { mount: Rigid::new(turned(178.0, -18.0, 2.0), DVec3::new(0.03, 0.05, 0.1)), delay: 0.0 };
        let fit = solve(&pairs, Some(&known)).unwrap();
        assert!(fit.known.mounting.mount.apart(&watched.mount).1 < 0.006, "{fit:?}");
    }

    #[test]
    fn glitches_count_for_little() {
        for seed in 0..5 {
            let mut watched = Watched::real(seed);
            let mut pairs = pairs(&mut watched);
            let (count, mut random) = (pairs.len(), Random::new(seed));
            for number in 0..count / 12 {
                let pair = &mut pairs[number * 7919 % count];
                pair.headset.translation += random.even_vector() * 0.03 + DVec3::Y * 0.03;
                pair.headset.rotation *= turned(4.0 * random.even(), 3.0, 0.0);
            }
            let fit = solve(&pairs, None).unwrap();
            assert!(fit.known.mounting.mount.apart(&watched.mount).1 < 0.008 && fit.used < fit.total, "{fit:?}");
        }
    }

    #[test]
    fn a_bad_calibration_is_better_than_none() {
        // Loose straps, or a headset that sees its room badly.
        let mut watched = Watched { noise_mm: 14.0, noise_degrees: 1.2, ..Watched::real(2) };
        let fit = solve(&pairs(&mut watched), None).unwrap();
        assert!(fit.error_mm > 15.0, "it says how bad it is: {fit:?}");
        assert!(fit.known.mounting.mount.apart(&watched.mount).1 < 0.02, "{fit:?}");
        // Little movement is enough as well.
        let mut watched = Watched { swing: [20.0, 8.0, 3.0], ..Watched::real(3) };
        let fit = solve(&pairs(&mut watched), None).unwrap();
        assert!(fit.known.mounting.mount.apart(&watched.mount).1 < 0.03, "{fit:?}");
    }

    #[test]
    fn turning_only_sideways_is_refused() {
        let refusal = solve(&pairs(&mut Watched { swing: [60.0, 0.0, 0.0], ..Watched::real(4) }), None).unwrap_err();
        assert_eq!(refusal, Refusal::TooLittleMovement(vec![Movement::LookUpAndDown, Movement::Tilt]));
        assert_eq!(refusal.to_string(), "There was too little movement. Turn your head, look up and down, and tilt it to both sides.");
    }

    #[test]
    fn few_pairs_are_refused() {
        let few = pairs(&mut Watched::real(5)).split_off(540);
        assert_eq!(solve(&few, None), Err(Refusal::TooFewPairs));
        assert_eq!(solve(&[], None), Err(Refusal::TooFewPairs));
    }

    #[test]
    fn a_device_that_is_not_on_the_headset_is_refused() {
        // At the end of a stick: it moves along, but it's no mount.
        let far = Rigid::new(turned(10.0, 0.0, 0.0), DVec3::new(0.0, 0.6, 0.45));
        let refusal = solve(&pairs(&mut Watched { mount: far, ..Watched::new(7) }), None).unwrap_err();
        assert!(matches!(refusal, Refusal::TooFarAway(metres) if (metres - 0.75).abs() < 0.05), "{refusal:?}");
        // Held in the hand: it moves by itself.
        let refusal = solve(&pairs(&mut Watched { loose: 0.2, ..Watched::real(8) }), None).unwrap_err();
        assert!(matches!(refusal, Refusal::DoesNotFit { .. }), "{refusal:?}");
    }

    #[test]
    fn what_is_not_a_number_is_left_out() {
        let mut watched = Watched::new(9);
        let mut pairs = pairs(&mut watched);
        pairs[3].device.place.translation.x = f64::NAN;
        pairs[70].headset.rotation = DQuat::from_xyzw(f64::NAN, 0.0, 0.0, 1.0);
        pairs[90].headset.rotation = DQuat::from_xyzw(0.0, 0.0, 0.0, 0.0);
        assert!(solve(&pairs, None).unwrap().known.mounting.mount.apart(&watched.mount).1 < 1e-3);
    }
}
