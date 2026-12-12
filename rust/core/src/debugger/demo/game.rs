//! The example program explicitly includes a small window of its own source.
//! A client never opens a file on the basis of an incoming source label.
use super::*;

impl DemoTarget {
    pub(super) fn begin_turn(&mut self) -> Result<()> {
        self.report("turn", "begin_turn", None)
    }

    /// Advance until the owner requests shutdown or the run duration elapses.
    pub fn run(mut self, stop: &AtomicBool, duration: Option<Duration>) -> Result<()> {
        let start = Instant::now();
        let running = || {
            !stop.load(Ordering::Relaxed) && duration.is_none_or(|limit| start.elapsed() < limit)
        };
        while self.wait_for_run(&running)? {
            if !self.take_hit(Frame::here("run"), &running)? {
                break;
            }
            self.report("turn_end", "run", None)?;
            if !self.wait_for_run(&running)? {
                break;
            }
            self.turn = self.turn.saturating_add(1);
            self.begin_turn()?;
        }
        retry_lock(|| self.data.retire())?;
        self.debug.finish()
    }

    fn take_hit(&mut self, caller: Frame, running: &impl Fn() -> bool) -> Result<bool> {
        self.report("damage", "take_hit", Some(caller.clone()))?;
        if !self.wait_for_run(running)? {
            return Ok(false);
        }
        let health = self.health()?;
        let next = if health <= 27 { 100 } else { health - 27 };
        self.set_health(next)?;
        self.report("applied", "take_hit", Some(caller))?;
        self.wait_for_run(running)
    }

    #[track_caller]
    fn report(&mut self, label: &str, function: &str, caller: Option<Frame>) -> Result<()> {
        const PROGRAM: &str = include_str!("game.rs");
        let (before, after) = match label {
            "damage" => (1, 7),
            "applied" => (7, 1),
            "turn_end" => (3, 5),
            _ => (2, 6),
        };
        let frame = Frame::here(function).with_source(PROGRAM, before, after)?;
        let mut point = Checkpoint::new(label, frame);
        if let Some(caller) = caller {
            point = point.caller(caller.with_source(PROGRAM, 2, 6)?);
        }
        point.variables = self.variables()?;
        self.debug.checkpoint(point)?;
        Ok(())
    }
}
