//! Scoring rules per sport, for the scoreboard overlay and the phone score page.
//!
//! - Bóng đá, bóng rổ, khác: one running score (bóng rổ: +1/+2/+3, team fouls).
//! - Bóng chuyền, cầu lông, pickleball, bóng bàn: points per set / game; a set ends at the
//!   target with a 2-point lead (cầu lông caps at 30), the match at the "best of" count.
//! - Tennis: 0/15/30/40/AD (or golden point), games, sets, tie-break at 6–6, optional
//!   super tie-break instead of the deciding set.
//!
//! "rally(team)" = team won the rally: it also moves the serve the way the sport does
//! (pickleball side-out: only the serving side scores, server 1 → 2 → side out).

use crate::overlay::Score;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Sport {
    #[default]
    Football,
    Basketball,
    Volleyball,
    Tennis,
    Pickleball,
    Badminton,
    TableTennis,
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// points to win a set / game (tennis: games to win a set)
    pub points: i32,
    /// deciding set: points (bóng chuyền 15); tennis: super tie-break points, 0 = a normal set
    pub last_points: i32,
    /// lead needed (2)
    pub win_by: i32,
    /// hard cap (cầu lông 30), 0 = none
    pub cap: i32,
    /// sets / games in the match: 3, 5…
    pub best_of: i32,
    /// pickleball traditional scoring: only the serving side scores
    pub side_out: bool,
    /// pickleball doubles: two servers per side
    pub doubles: bool,
    /// tennis no-ad: the point at 40–40 decides the game
    pub golden_point: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Sport::Football.rules()
    }
}

impl Sport {
    pub const ALL: [Sport; 8] = [Sport::Football, Sport::Basketball, Sport::Volleyball, Sport::Tennis, Sport::Pickleball, Sport::Badminton, Sport::TableTennis, Sport::Other];

    pub fn label(self) -> &'static str {
        match self {
            Sport::Football => "Bóng đá",
            Sport::Basketball => "Bóng rổ",
            Sport::Volleyball => "Bóng chuyền",
            Sport::Tennis => "Tennis",
            Sport::Pickleball => "Pickleball",
            Sport::Badminton => "Cầu lông",
            Sport::TableTennis => "Bóng bàn",
            Sport::Other => "Khác",
        }
    }

    /// short id used by the remote API (sport=tennis)
    pub fn id(self) -> &'static str {
        match self {
            Sport::Football => "football",
            Sport::Basketball => "basketball",
            Sport::Volleyball => "volleyball",
            Sport::Tennis => "tennis",
            Sport::Pickleball => "pickleball",
            Sport::Badminton => "badminton",
            Sport::TableTennis => "tabletennis",
            Sport::Other => "other",
        }
    }

    pub fn from_id(s: &str) -> Option<Sport> {
        let s = s.trim().to_lowercase().replace([' ', '-', '_'], "");
        Sport::ALL.into_iter().find(|x| x.id() == s || x.label().to_lowercase().replace(' ', "") == s)
    }

    /// played in sets / games (columns on the board)
    pub fn has_sets(self) -> bool {
        matches!(self, Sport::Volleyball | Sport::Tennis | Sport::Pickleball | Sport::Badminton | Sport::TableTennis)
    }

    /// what one set is called on screen
    pub fn set_name(self) -> &'static str {
        match self {
            Sport::Pickleball => "Game",
            Sport::Badminton | Sport::TableTennis => "Ván",
            _ => "Set",
        }
    }

    pub fn rules(self) -> Rules {
        let r = Rules { points: 0, last_points: 0, win_by: 2, cap: 0, best_of: 1, side_out: false, doubles: true, golden_point: false };
        match self {
            Sport::Volleyball => Rules { points: 25, last_points: 15, best_of: 5, ..r },
            Sport::Tennis => Rules { points: 6, last_points: 0, best_of: 3, ..r },
            Sport::Pickleball => Rules { points: 11, last_points: 11, best_of: 3, side_out: true, ..r },
            Sport::Badminton => Rules { points: 21, last_points: 21, best_of: 3, cap: 30, ..r },
            Sport::TableTennis => Rules { points: 11, last_points: 11, best_of: 5, ..r },
            _ => r,
        }
    }

    /// default period text
    pub fn period(self) -> &'static str {
        match self {
            Sport::Football => "Hiệp 1",
            Sport::Basketball => "Q1",
            _ => "",
        }
    }
}

/// the scoring part of a Score (for undo)
#[derive(Clone, Debug, PartialEq)]
pub struct ScoreSnap {
    score: [i32; 2],
    sets: Vec<[i32; 2]>,
    games: [i32; 2],
    serve: u8,
    server_no: u8,
    first_serve: u8,
    fouls: [i32; 2],
    red: [i32; 2],
    period: String,
}

fn other(team: u8) -> u8 {
    if team == 1 {
        2
    } else {
        1
    }
}

/// someone won a set / game at these points?
fn won(a: i32, b: i32, target: i32, win_by: i32, cap: i32) -> Option<usize> {
    for (i, (me, them)) in [(a, b), (b, a)].into_iter().enumerate() {
        if cap > 0 && me >= cap {
            return Some(i);
        }
        if me >= target && me - them >= win_by.max(1) {
            return Some(i);
        }
    }
    None
}

impl Score {
    pub fn points(&self) -> [i32; 2] {
        [self.score_a, self.score_b]
    }

    fn set_points(&mut self, p: [i32; 2]) {
        self.score_a = p[0];
        self.score_b = p[1];
    }

    pub fn snapshot(&self) -> ScoreSnap {
        ScoreSnap { score: self.points(), sets: self.sets.clone(), games: self.games, serve: self.serve, server_no: self.server_no, first_serve: self.first_serve, fouls: self.fouls, red: self.red, period: self.period.clone() }
    }

    pub fn restore(&mut self, s: ScoreSnap) {
        self.set_points(s.score);
        self.sets = s.sets;
        self.games = s.games;
        self.serve = s.serve;
        self.server_no = s.server_no;
        self.first_serve = s.first_serve;
        self.fouls = s.fouls;
        self.red = s.red;
        self.period = s.period;
    }

    /// sets won by A and B
    pub fn sets_won(&self) -> [i32; 2] {
        let mut w = [0, 0];
        for s in &self.sets {
            if s[0] > s[1] {
                w[0] += 1;
            } else if s[1] > s[0] {
                w[1] += 1;
            }
        }
        w
    }

    fn need(&self) -> i32 {
        self.rules.best_of.max(1) / 2 + 1
    }

    /// winner of the match (0 = A, 1 = B)
    pub fn winner(&self) -> Option<usize> {
        if !self.sport.has_sets() {
            return None;
        }
        let w = self.sets_won();
        let n = self.need();
        (0..2).find(|&i| w[i] >= n)
    }

    /// the set being played is the last possible one
    pub fn deciding(&self) -> bool {
        let w = self.sets_won();
        let n = self.need();
        n > 1 && w[0] == n - 1 && w[1] == n - 1
    }

    /// tennis: tie-break game (6–6), or a super tie-break replacing the deciding set
    pub fn tiebreak(&self) -> bool {
        self.sport == Sport::Tennis && (self.super_tiebreak() || (self.games[0] == self.rules.points && self.games[1] == self.rules.points))
    }

    fn super_tiebreak(&self) -> bool {
        self.sport == Sport::Tennis && self.rules.last_points > 0 && self.deciding()
    }

    /// points needed in the set / game being played
    pub fn target(&self) -> i32 {
        if self.deciding() && self.rules.last_points > 0 {
            self.rules.last_points
        } else {
            self.rules.points
        }
    }

    /// switch to another sport: its rules, period, clock; the match starts again
    pub fn apply_sport(&mut self, sport: Sport) {
        self.sport = sport;
        self.rules = sport.rules();
        self.period = sport.period().to_string();
        match sport {
            Sport::Football => {
                self.clock_mode = crate::overlay::TimerMode::Up;
                self.half_s = 45 * 60;
            }
            Sport::Basketball => {
                self.clock_mode = crate::overlay::TimerMode::Down;
                self.half_s = 10 * 60;
            }
            _ => self.clock = false,
        }
        self.reset_match();
    }

    /// 0–0, no sets, first serve to A
    pub fn reset_match(&mut self) {
        self.set_points([0, 0]);
        self.sets.clear();
        self.games = [0, 0];
        self.fouls = [0, 0];
        self.red = [0, 0];
        self.serve = if self.sport.has_sets() { 1 } else { 0 };
        self.first_serve = 1;
        // pickleball doubles: the first serve of a game is "server 2" (0-0-2)
        self.server_no = if self.sport == Sport::Pickleball && self.rules.side_out && self.rules.doubles { 2 } else { 1 };
        if !self.sport.period().is_empty() {
            self.period = self.sport.period().to_string();
        }
    }

    /// add points to a team (no rules: corrections, basketball +2/+3)
    pub fn add(&mut self, team: usize, delta: i32) {
        let v = if team == 0 { &mut self.score_a } else { &mut self.score_b };
        *v = (*v + delta).max(0);
    }

    /// team (0 = A, 1 = B) won a point / rally: score, serve and sets follow the sport
    pub fn rally(&mut self, team: usize) {
        if self.winner().is_some() {
            return;
        }
        let t = team as u8 + 1;
        match self.sport {
            Sport::Football | Sport::Basketball | Sport::Other => self.add(team, 1),
            Sport::Tennis => self.tennis_point(team),
            Sport::Pickleball if self.rules.side_out => {
                if self.serve == t || self.serve == 0 {
                    self.serve = t;
                    self.add(team, 1);
                    self.check_set();
                } else if self.rules.doubles && self.server_no == 1 {
                    self.server_no = 2;
                } else {
                    self.serve = t;
                    self.server_no = 1;
                }
            }
            Sport::TableTennis => {
                self.add(team, 1);
                if !self.check_set() {
                    self.table_tennis_serve();
                }
            }
            _ => {
                // rally scoring: the winner of the rally serves
                self.add(team, 1);
                self.serve = t;
                self.check_set();
            }
        }
    }

    /// end of a set / game? then store it and start the next one
    fn check_set(&mut self) -> bool {
        let p = self.points();
        if won(p[0], p[1], self.target(), self.rules.win_by, self.rules.cap).is_some() {
            self.close_set(p);
            true
        } else {
            false
        }
    }

    fn close_set(&mut self, result: [i32; 2]) {
        self.sets.push(result);
        self.set_points([0, 0]);
        self.games = [0, 0];
        self.first_serve = other(self.first_serve);
        match self.sport {
            Sport::TableTennis => self.serve = self.first_serve,
            Sport::Pickleball if self.rules.side_out => {
                self.server_no = if self.rules.doubles { 2 } else { 1 };
            }
            _ => {}
        }
    }

    /// end the set now, whatever the score (referee decision, retirement)
    pub fn next_set(&mut self) {
        if !self.sport.has_sets() {
            return;
        }
        let r = if self.sport == Sport::Tennis { self.games } else { self.points() };
        self.close_set(r);
        if self.sport == Sport::Tennis {
            self.serve = other(self.serve.max(1));
        }
    }

    fn table_tennis_serve(&mut self) {
        let p = self.points();
        let total = p[0] + p[1];
        let deuce = self.target() - 1;
        let switches = if p[0] >= deuce && p[1] >= deuce { deuce + (total - 2 * deuce) } else { total / 2 };
        self.serve = if switches % 2 == 0 { self.first_serve } else { other(self.first_serve) };
    }

    fn tennis_point(&mut self, team: usize) {
        if self.serve == 0 {
            self.serve = 1;
        }
        self.add(team, 1);
        let p = self.points();
        if self.tiebreak() {
            let total = p[0] + p[1];
            let target = if self.super_tiebreak() { self.rules.last_points } else { 7 };
            if won(p[0], p[1], target, 2, 0).is_some() {
                // the player who received first in the tie-break serves the next set
                let toggles = total / 2; // toggles happened after points 1, 3, 5… of the tie-break
                let tb_first = if toggles % 2 == 0 { self.serve } else { other(self.serve) };
                let mut g = self.games;
                g[team] += 1;
                if self.super_tiebreak() {
                    g = if team == 0 { [1, 0] } else { [0, 1] };
                }
                self.close_set(g);
                self.serve = other(tb_first);
            } else if total % 2 == 1 {
                self.serve = other(self.serve);
            }
            return;
        }
        let golden = self.rules.golden_point && p[0] >= 3 && p[1] >= 3;
        if won(p[0], p[1], 4, if golden { 1 } else { 2 }, 0).is_some() {
            self.set_points([0, 0]);
            self.games[team] += 1;
            self.serve = other(self.serve);
            let g = self.games;
            let six = self.rules.points.max(1);
            if won(g[0], g[1], six, 2, 0).is_some() {
                self.close_set(g);
            }
        }
    }

    /// give the serve to a team (0 = A, 1 = B), or None = to the other side
    pub fn set_serve(&mut self, team: Option<usize>) {
        self.serve = match team {
            Some(t) => t as u8 + 1,
            None => other(self.serve.max(1)),
        };
        if self.sets.is_empty() && self.points() == [0, 0] && self.games == [0, 0] {
            self.first_serve = self.serve;
        }
        if self.sport == Sport::Pickleball && self.rules.side_out {
            self.server_no = 1;
        }
    }

    /// teams change ends: everything of A goes to B and back
    pub fn swap_sides(&mut self) {
        std::mem::swap(&mut self.team_a, &mut self.team_b);
        std::mem::swap(&mut self.score_a, &mut self.score_b);
        std::mem::swap(&mut self.color_a, &mut self.color_b);
        std::mem::swap(&mut self.logo_a, &mut self.logo_b);
        for s in self.sets.iter_mut() {
            s.swap(0, 1);
        }
        self.games.swap(0, 1);
        self.fouls.swap(0, 1);
        self.red.swap(0, 1);
        if self.serve > 0 {
            self.serve = other(self.serve);
        }
        self.first_serve = other(self.first_serve);
    }

    /// what the big box shows for a team: goals, points of the set, or 0/15/30/40/AD
    pub fn point_label(&self, team: usize) -> String {
        let p = self.points();
        if self.sport != Sport::Tennis || self.tiebreak() {
            return p[team].to_string();
        }
        let (me, them) = (p[team], p[1 - team]);
        if me >= 3 && them >= 3 {
            return if me > them && !self.rules.golden_point {
                "AD".into()
            } else {
                "40".into()
            };
        }
        ["0", "15", "30", "40"].get(me.clamp(0, 3) as usize).unwrap_or(&"40").to_string()
    }

    /// small set columns: finished sets, then (tennis) the games of this set
    pub fn columns(&self) -> Vec<[i32; 2]> {
        let mut c = self.sets.clone();
        if self.sport == Sport::Tennis && self.winner().is_none() {
            c.push(self.games);
        }
        c
    }

    /// "Set 3", "Tie-break", "Kết thúc", or the period typed by the operator
    pub fn period_label(&self) -> String {
        if !self.sport.has_sets() {
            return self.period.trim().to_string();
        }
        if self.winner().is_some() {
            return "KẾT THÚC".into();
        }
        if !self.period.trim().is_empty() {
            return self.period.trim().to_string();
        }
        if self.tiebreak() {
            return if self.super_tiebreak() { "Super tie-break".into() } else { "Tie-break".into() };
        }
        format!("{} {}", self.sport.set_name(), self.sets.len() + 1)
    }

    /// pickleball side-out call: "4-2-1" (server's score, receiver's score, server number)
    pub fn call(&self) -> Option<String> {
        if self.sport != Sport::Pickleball || !self.rules.side_out || self.serve == 0 {
            return None;
        }
        let p = self.points();
        let (me, them) = if self.serve == 1 { (p[0], p[1]) } else { (p[1], p[0]) };
        Some(if self.rules.doubles { format!("{me}-{them}-{}", self.server_no) } else { format!("{me}-{them}") })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(sport: Sport) -> Score {
        let mut s = Score::default();
        s.apply_sport(sport);
        s
    }

    fn rallies(s: &mut Score, seq: &str) {
        for c in seq.chars() {
            match c {
                'a' => s.rally(0),
                'b' => s.rally(1),
                _ => {}
            }
        }
    }

    #[test]
    fn volleyball_sets_and_deciding_set() {
        let mut s = with(Sport::Volleyball);
        rallies(&mut s, &"a".repeat(24));
        assert_eq!(s.points(), [24, 0]);
        rallies(&mut s, &"b".repeat(24));
        rallies(&mut s, "a"); // 25-24: not yet
        assert!(s.sets.is_empty());
        rallies(&mut s, "a"); // 26-24
        assert_eq!(s.sets, vec![[26, 24]]);
        assert_eq!(s.points(), [0, 0]);
        assert_eq!(s.serve, 1);
        // 1-1, 2-1, 2-2 → deciding set to 15
        rallies(&mut s, &"b".repeat(25));
        rallies(&mut s, &"a".repeat(25));
        rallies(&mut s, &"b".repeat(25));
        assert!(s.deciding());
        assert_eq!(s.target(), 15);
        assert_eq!(s.period_label(), "Set 5");
        rallies(&mut s, &"a".repeat(15));
        assert_eq!(s.winner(), Some(0));
        assert_eq!(s.period_label(), "KẾT THÚC");
        rallies(&mut s, "b"); // ignored after the end
        assert_eq!(s.points(), [0, 0]);
    }

    #[test]
    fn badminton_cap() {
        let mut s = with(Sport::Badminton);
        for _ in 0..29 {
            rallies(&mut s, "ab");
        }
        assert_eq!(s.points(), [29, 29]);
        rallies(&mut s, "b");
        assert_eq!(s.sets, vec![[29, 30]]);
    }

    #[test]
    fn tennis_points_games_tiebreak() {
        let mut s = with(Sport::Tennis);
        assert_eq!(s.point_label(0), "0");
        rallies(&mut s, "aab");
        assert_eq!((s.point_label(0).as_str(), s.point_label(1).as_str()), ("30", "15"));
        rallies(&mut s, "abb"); // 40-40
        assert_eq!((s.point_label(0).as_str(), s.point_label(1).as_str()), ("40", "40"));
        rallies(&mut s, "a");
        assert_eq!(s.point_label(0), "AD");
        rallies(&mut s, "a");
        assert_eq!(s.games, [1, 0]);
        assert_eq!(s.serve, 2, "serve changes every game");
        // games to 6-6
        for _ in 0..5 {
            rallies(&mut s, "bbbb");
            rallies(&mut s, "aaaa");
        }
        rallies(&mut s, "bbbb");
        assert_eq!(s.games, [6, 6]);
        assert!(s.tiebreak());
        assert_eq!(s.period_label(), "Tie-break");
        let first = s.serve;
        rallies(&mut s, "a");
        assert_ne!(s.serve, first, "serve changes after the first tie-break point");
        rallies(&mut s, "a");
        assert_ne!(s.serve, first);
        rallies(&mut s, "aaaaa"); // 7-0
        assert_eq!(s.sets, vec![[7, 6]]);
        assert_eq!(s.games, [0, 0]);
        assert_eq!(s.serve, other(first), "receiver of the first tie-break point serves next");
        assert_eq!(s.columns(), vec![[7, 6], [0, 0]]);
    }

    #[test]
    fn tennis_golden_point_and_super_tiebreak() {
        let mut s = with(Sport::Tennis);
        s.rules.golden_point = true;
        s.rules.last_points = 10;
        rallies(&mut s, "aaabbb");
        assert_eq!(s.point_label(0), "40");
        rallies(&mut s, "b");
        assert_eq!(s.games, [0, 1]);
        s.sets = vec![[6, 3], [4, 6]];
        s.games = [0, 0];
        s.set_points([0, 0]);
        assert!(s.tiebreak());
        assert_eq!(s.period_label(), "Super tie-break");
        rallies(&mut s, &"a".repeat(9));
        assert_eq!(s.point_label(0), "9");
        rallies(&mut s, "a");
        assert_eq!(s.sets.last(), Some(&[1, 0]));
        assert_eq!(s.winner(), Some(0));
    }

    #[test]
    fn pickleball_side_out() {
        let mut s = with(Sport::Pickleball);
        assert_eq!(s.call().as_deref(), Some("0-0-2"));
        rallies(&mut s, "a");
        assert_eq!(s.points(), [1, 0]);
        rallies(&mut s, "b"); // first serve of the game: side out at once
        assert_eq!((s.serve, s.server_no), (2, 1));
        assert_eq!(s.call().as_deref(), Some("0-1-1"));
        rallies(&mut s, "a"); // B loses the rally: second server
        assert_eq!((s.serve, s.server_no), (2, 2));
        rallies(&mut s, "b");
        assert_eq!(s.points(), [1, 1]);
        rallies(&mut s, "a"); // side out to A
        assert_eq!((s.serve, s.server_no), (1, 1));
        // A runs to 11
        rallies(&mut s, &"a".repeat(10));
        assert_eq!(s.sets, vec![[11, 1]]);
        assert_eq!(s.call().as_deref(), Some("0-0-2"));
    }

    #[test]
    fn table_tennis_serve_rotation() {
        let mut s = with(Sport::TableTennis);
        assert_eq!(s.serve, 1);
        rallies(&mut s, "a");
        assert_eq!(s.serve, 1);
        rallies(&mut s, "b");
        assert_eq!(s.serve, 2, "two serves each");
        rallies(&mut s, "ab");
        assert_eq!(s.serve, 1);
        // to 10-10: then one serve each
        rallies(&mut s, &"ab".repeat(8));
        assert_eq!(s.points(), [10, 10]);
        let a = s.serve;
        rallies(&mut s, "a");
        assert_ne!(s.serve, a);
        rallies(&mut s, "a");
        assert_eq!(s.sets, vec![[12, 10]]);
        assert_eq!(s.serve, 2, "the other player serves first in the next game");
    }

    #[test]
    fn football_basketball_and_undo() {
        let mut s = with(Sport::Basketball);
        assert_eq!(s.period, "Q1");
        s.add(0, 3);
        s.add(1, 2);
        let snap = s.snapshot();
        s.rally(0);
        s.fouls[1] += 1;
        assert_eq!(s.points(), [4, 2]);
        s.restore(snap);
        assert_eq!(s.points(), [3, 2]);
        assert_eq!(s.fouls, [0, 0]);
        assert_eq!(s.winner(), None);
        assert!(s.columns().is_empty());
        let s = with(Sport::Football);
        assert_eq!(s.period_label(), "Hiệp 1");
        assert_eq!(Sport::from_id("Bóng chuyền"), Some(Sport::Volleyball));
        assert_eq!(Sport::from_id("table-tennis"), Some(Sport::TableTennis));
        let mut v = with(Sport::Volleyball);
        v.team_a = "A".into();
        rallies(&mut v, &"a".repeat(25));
        rallies(&mut v, "bb");
        v.swap_sides();
        assert_eq!((v.team_b.as_str(), v.sets[0], v.points(), v.serve), ("A", [0, 25], [2, 0], 1));
        v.set_serve(None);
        assert_eq!(v.serve, 2);
    }
}
