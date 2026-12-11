//! Implementation of zone info's [`ZoneRecord`]

use core::{iter::Peekable, str::Lines};

use alloc::{borrow::ToOwned, string::String, vec::Vec};
use hashbrown::HashMap;

use crate::{
    compiler::{CompiledTransitions, LocalTimeRecord},
    parser::{
        next_split, remove_comments, ContextParse, LineParseContext, TryFromStr, ZoneInfoParseError,
    },
    posix::PosixTimeZone,
    rule::{Rule, Rules},
    transition::{MergeEligibility, Transition, TransitionAccumulator},
    types::{
        zone::{AbbreviationFormat, RuleIdentifier, UntilDateTime},
        QualifiedTimeKind, Time,
    },
};

/// The zone build context.
///
/// This struct is primarily used as an intermediary type that tracks
/// the state of a zone build across year boundaries.
#[derive(Debug, Clone)]
pub(crate) struct ZoneBuildContext {
    pub(crate) saving: Time,
    pub(crate) epoch_year: i64,
    /// Universal time
    pub(crate) year_seconds: i64,
    /// Universal time
    pub(crate) use_start: i64,
    pub(crate) use_start_year: i32,
    pub(crate) start_kind: QualifiedTimeKind,
    pub(crate) previous_offset: i64,
    pub(crate) previous_rule: RuleIdentifier,
    pub(crate) previous_letter: Option<String>,
    pub(crate) previous_format: String,
}

impl Default for ZoneBuildContext {
    fn default() -> Self {
        Self {
            saving: Time::default(),
            epoch_year: 0,
            year_seconds: 0,
            use_start: i64::MIN,
            use_start_year: 0,
            start_kind: QualifiedTimeKind::Universal,
            previous_offset: 0,
            previous_rule: RuleIdentifier::None,
            previous_letter: None,
            previous_format: String::default(),
        }
    }
}

impl ZoneBuildContext {
    pub(crate) fn new(first_zone_line: &ZoneEntry) -> Self {
        let (use_start, use_start_year) = first_zone_line
            .date
            .map(|dt| {
                (
                    dt.as_precise_ut_time(first_zone_line.std_offset.as_secs(), 0),
                    dt.date.year,
                )
            })
            .unwrap_or((i64::MIN, 0));
        Self {
            use_start, // NOTE: use_start would be the initial transition
            use_start_year,
            saving: Time::default(),
            previous_offset: first_zone_line.std_offset.as_secs(),
            previous_rule: RuleIdentifier::None,
            previous_format: first_zone_line.format.format(
                first_zone_line.std_offset.as_secs(),
                None,
                false,
            ),
            ..Default::default()
        }
    }

    /// Context for a first zone line governed by rules, which fire from the
    /// beginning of time.
    pub(crate) fn from_rules(initial: &LocalTimeRecord, first_year: i32) -> Self {
        Self {
            use_start: i64::MIN,
            use_start_year: first_year,
            saving: initial.saving,
            previous_offset: initial.offset,
            previous_format: initial.designation.clone(),
            previous_letter: initial.letter.clone(),
            ..Default::default()
        }
    }

    /// Update's the build context with the zone entry info and the last transition data.
    pub(crate) fn update_for_zone_entry(&mut self, zone: &ZoneEntry, last: Option<&Transition>) {
        let (savings, format, letter) = last
            .map(|transition| {
                (
                    transition.savings,
                    zone.format.format(
                        zone.std_offset.as_secs() + transition.savings.as_secs(),
                        transition.letter.as_deref(),
                        transition.savings != Time::default(),
                    ),
                    transition.letter.clone(),
                )
            })
            .unwrap_or((
                Time::default(),
                zone.format.format(zone.std_offset.as_secs(), None, false),
                None,
            ));
        self.saving = savings;
        self.previous_offset = zone.std_offset.as_secs() + savings.as_secs();
        self.previous_rule = zone.rule.clone();
        self.previous_letter = letter;
        self.previous_format = format;

        if let Some(use_until) = zone.date {
            self.start_kind = use_until.time.time_kind();
            self.use_start =
                use_until.as_precise_ut_time(zone.std_offset.as_secs(), savings.as_secs());
            self.use_start_year = use_until.date.year;
            self.year_seconds = match self.start_kind {
                QualifiedTimeKind::Universal => self.epoch_year,
                QualifiedTimeKind::Standard => self.epoch_year + zone.std_offset.as_secs(),
                // Uh, how to handle dst. Does it matter? This will prob blow up on southern hemisphere
                QualifiedTimeKind::Local => {
                    self.epoch_year + zone.std_offset.as_secs() + self.saving.as_secs()
                }
            };
        }
    }

    pub(crate) fn update_previous_transition(
        &mut self,
        zone: &ZoneEntry,
        last: Option<&Transition>,
    ) {
        if let Some(transition) = last {
            self.saving = transition.savings;
            self.previous_offset = transition.offset;
            self.previous_rule = zone.rule.clone();
            self.previous_letter = transition.letter.clone();
            self.previous_format = transition.format.clone();
        }
    }
}

/// `ZoneEntry` represents a single row in a `ZoneTable`
#[derive(Debug, Clone, PartialEq)]
pub struct ZoneEntry {
    // Standard offset in seconds
    pub std_offset: Time,
    // Rule  in use
    pub rule: RuleIdentifier,
    // String format
    pub format: AbbreviationFormat,
    // Date until
    pub date: Option<UntilDateTime>,
}

impl ZoneEntry {
    /// The `LocalTimeRecord` before the zone's first transition. A line governed
    /// by rules starts on `initial_rule`.
    pub(crate) fn get_first_local_time_record(
        &self,
        initial_rule: Option<&Rule>,
    ) -> LocalTimeRecord {
        let saving = initial_rule.map_or(Time::default(), |rule| rule.save);
        let letter = initial_rule.and_then(|rule| rule.letter.clone());
        let offset = self.std_offset.as_secs() + saving.as_secs();
        LocalTimeRecord {
            offset,
            // An assumption
            saving,
            designation: self
                .format
                .format(offset, letter.as_deref(), saving != Time::default()),
            letter,
        }
    }
}

impl TryFromStr<LineParseContext> for ZoneEntry {
    type Error = ZoneInfoParseError;
    fn try_from_str(s: &str, ctx: &mut LineParseContext) -> Result<Self, Self::Error> {
        ctx.enter("ZoneEntry");
        let mut splits = s.split_whitespace();
        let std_offset = splits
            .next()
            .ok_or(ZoneInfoParseError::unexpected_eol(ctx))?
            .context_parse::<Time>(ctx)?;
        let rule = next_split(&mut splits, ctx)?.context_parse::<RuleIdentifier>(ctx)?;
        let format = splits
            .next()
            .ok_or(ZoneInfoParseError::unexpected_eol(ctx))?
            .context_parse::<AbbreviationFormat>(ctx)?;
        let datetime = splits.collect::<Vec<&str>>();
        let date = if datetime.is_empty() {
            None
        } else {
            let dt_str = datetime.join(" \t");
            Some(dt_str.context_parse::<UntilDateTime>(ctx)?)
        };

        ctx.exit();
        Ok(ZoneEntry {
            std_offset,
            rule,
            format,
            date,
        })
    }
}

// TODO: Potentially remove the first record from the
// table. The first record is compiled separately
// anyways, so that would clean that up.
/// The `ZoneRecord` represents the zoneinfo files' Zone record.
///
/// A ZoneRecord is made up of a single record, with zero or
/// more continuation lines.
///
/// # Example
///
/// The `America/Chicago` zone record
///
/// ```txt
/// # Zone    NAME        STDOFF    RULES    FORMAT    [UNTIL]
/// Zone America/Chicago    -5:50:36 -    LMT    1883 Nov 18 18:00u
///             -6:00    US    C%sT    1920
///             -6:00    Chicago    C%sT    1936 Mar  1  2:00
///             -5:00    -    EST    1936 Nov 15  2:00
///             -6:00    Chicago    C%sT    1942
///             -6:00    US    C%sT    1946
///             -6:00    Chicago    C%sT    1967
///             -6:00    US    C%sT
/// ```
///
#[derive(Debug, Clone, Default)]
pub struct ZoneRecord {
    /// The zone entries of the `ZoneRecord`
    pub entries: Vec<ZoneEntry>,
    /// Any associated rules for the zone table.
    pub associates: HashMap<String, Rules>,
}

impl IntoIterator for ZoneRecord {
    type Item = ZoneEntry;
    type IntoIter = alloc::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter()
    }
}

impl ZoneRecord {
    pub fn get_posix_time_zone(&self) -> PosixTimeZone {
        let entry = self
            .entries
            .last()
            .expect("At least one entry should exist.");
        match &entry.rule {
            RuleIdentifier::None => PosixTimeZone::from_zone_and_savings(entry, Time::default()),
            RuleIdentifier::Numeric(t) => PosixTimeZone::from_zone_and_savings(entry, *t),
            RuleIdentifier::Named(id) => {
                let rules_table = self.associates.get(id).expect("rules must be associated");
                let last_rules = rules_table.get_last_rules();
                PosixTimeZone::from_zone_and_rules(entry, &last_rules)
            }
        }
    }

    /// Associate the current `ZoneTable` with rules
    pub fn associate_rules(&mut self, rules: &HashMap<String, Rules>) {
        if self.associates.is_empty() {
            for entry in &mut self.entries {
                if let RuleIdentifier::Named(associate_rule) = &entry.rule {
                    if self.associates.contains_key(associate_rule) {
                        continue;
                    }
                    if let Some(rules) = rules.get(associate_rule).cloned() {
                        let _ = self.associates.insert(associate_rule.clone(), rules);
                    }
                }
            }
        }
    }

    pub(crate) fn compile(&self) -> CompiledTransitions {
        let first = self
            .entries
            .first()
            .expect("A well formed zone table must contain one line");
        // A first line governed by rules fires them from the beginning of time;
        // any other first line only provides the initial record.
        let first_line_rules = match &first.rule {
            RuleIdentifier::Named(id) => Some(
                self.associates
                    .get(id)
                    .expect("rules must be associated prior to compilation"),
            ),
            _ => None,
        };
        let (initial_record, mut context) = match first_line_rules {
            Some(rules) => {
                let initial_record = first.get_first_local_time_record(Some(rules.initial_rule()));
                let context = ZoneBuildContext::from_rules(&initial_record, rules.first_year());
                (initial_record, context)
            }
            None => (
                first.get_first_local_time_record(None),
                ZoneBuildContext::new(first),
            ),
        };
        let mut transitions = TransitionAccumulator::new();
        let skip_first = usize::from(first_line_rules.is_none());
        // We iterate through the zone lines.
        for (index, zone_line) in self.entries.iter().enumerate().skip(skip_first) {
            // Per `tz-how-to.hmtl`:
            //
            // > One wrinkle, not fully explained in zic.8.txt, is what happens when
            // > switching to a named rule. To what values should the SAVE and LETTER data be initialized?
            // >  - If at least one transition has happened, use the SAVE and LETTER
            // >    data from the most recent.
            // >  - If switching to a named rule before any transition has happened,
            // >    assume standard time (SAVE zero), and use the LETTER data from
            // >    the earliest transition with a SAVE of zero.
            //
            // Zone-line boundary: always emit; the merge step decides whether it
            // survives. The first line starts at the beginning of time, so it has none.
            let boundary = (index > 0).then(|| {
                let ZoneLineBoundary {
                    transition,
                    eligibility,
                } = self.handle_zone_line_transition(zone_line, &mut context);
                let at_time = transition.at_time;
                transitions.insert(transition, eligibility);
                context.update_previous_transition(zone_line, transitions.last());
                (at_time, eligibility)
            });

            // If the zone line is a steady state, i.e. it has no named Rule, we can
            // move on early.
            let RuleIdentifier::Named(rule_identifier) = &zone_line.rule else {
                // We need to update our context with current information.
                context.update_for_zone_entry(zone_line, transitions.last());
                continue;
            };

            let rules = self
                .associates
                .get(rule_identifier)
                .expect("rules must be associated prior to compilation");

            // We iterate through the continuation lines. The final continuation
            // line will not have an UntilDateTime value.
            if let Some(until_date) = zone_line.date {
                // We need to compute a range of timestamps that are in
                // the range of use_start..until_datetime. Where use_start
                // is the first transition and until_datetime is the first
                // transition time for the next line.

                // We've calculated our first transition, so now we need to determine
                // the range of years we are operating in. Why years? Because a Rule's
                // active FROM and TO fields are stored in years (with the obvious
                // caveats).
                let zone_line_year_range = context.use_start_year..=until_date.date.year;
                for year in zone_line_year_range {
                    // Assumption: Rules are returned in historical order, i.e. oldest
                    // to youngest. With this assumption, we assume that processing the
                    // rules in order should return a valid set of transitions that do
                    // not need to be filtered beyond checking it is within the bounds
                    // of the UNTIL datetime.
                    let mut rules_for_year = rules.rules_for_year(year);

                    // Sort the rules by their transition time in that year.
                    //
                    // We are simply doing a rough calculation of the datetime
                    // seconds and comparing them.
                    rules_for_year.sort_by(|r1, r2| {
                        let r1_time = r1.transition_time_for_year(
                            year,
                            &zone_line.std_offset,
                            &Time::default(),
                        );
                        let r2_time = r2.transition_time_for_year(
                            year,
                            &zone_line.std_offset,
                            &Time::default(),
                        );
                        r1_time.cmp(&r2_time)
                    });

                    // We need to sort our rules for the time they would take
                    // place in the year.

                    // NOTE: we can consume this vec as it is a clone.
                    for rule in rules_for_year {
                        let transition_time = rule.transition_time_for_year(
                            year,
                            &zone_line.std_offset,
                            &context.saving,
                        );
                        // We calculate the UNTIL date time seconds with the active savings value
                        let contextual_until_dt_secs = until_date.as_precise_ut_time(
                            zone_line.std_offset.as_secs(),
                            context.saving.as_secs(),
                        );
                        // If the transition time is in a valid range with the contextual_until_dt_secs,
                        // then we have a valid transition.
                        let offset = zone_line.std_offset.as_secs() + rule.save.as_secs();
                        let format =
                            zone_line
                                .format
                                .format(offset, rule.letter.as_deref(), rule.is_dst());
                        // Check with the transition time is in a valid range.
                        let within_range = (context.use_start..contextual_until_dt_secs)
                            .contains(&transition_time);
                        // Check whether the transition values consitute an transition, i.e.
                        // whether the local time record is different.
                        let is_different_rule = offset != context.previous_offset
                            || format != context.previous_format
                            || rule.is_dst() != (context.saving != Time::default());

                        if within_range && is_different_rule {
                            let transition = Transition {
                                at_time: transition_time,
                                offset,
                                dst: rule.is_dst(),
                                savings: rule.save,
                                letter: rule.letter,
                                time_type: rule.at.time_kind(),
                                format,
                            };
                            transitions.insert(transition, MergeEligibility::Pinned);
                            context.update_previous_transition(zone_line, transitions.last());
                        }
                    }
                }

                // We've reached the end of our year range, so we need to update our state
                // and find our final use_start.
                context.use_start = until_date
                    .as_precise_ut_time(zone_line.std_offset.as_secs(), context.saving.as_secs());
                context.use_start_year = until_date.date.year;
                context.start_kind = until_date.time.time_kind();
            } else {
                // We have entered into a continuation line that does not have
                // an UNTIL datetime
                let boundary_is_rule_firing = boundary
                    .is_some_and(|(_, eligibility)| eligibility == MergeEligibility::Pinned);

                // Find the last applicable rules. That represents the final POSIX time zone
                let last_rules = rules.get_last_rules();

                // Get the final year of the last rules.
                //
                // The final year first determines the highest based off the TO field
                // value. However, this value could be MAX or undefined, so it is set
                // using the maximum FROM value.
                let final_year = last_rules.final_year();

                // Transitions from rules that end are not described by the POSIX
                // string, so they all stay explicit. POSIX takes over after the first
                // max-rule transition that follows the last of them.
                let last_finite_rule_time =
                    rules.last_finite_rule_transition(&zone_line.std_offset);

                // The range has to reach use_start_year, which may be later than
                // final_year when the zone line starts after the last rules began.
                let stop_year = final_year.max(context.use_start_year);
                // POSIX picks up at the end of the boundary's year, so a handover
                // that would fall in a later year needs nothing explicit. A boundary
                // that is itself a rule firing is already the handover.
                let mut posix_covers_rest = boundary_is_rule_firing
                    && last_finite_rule_time.is_none_or(|last| context.use_start > last);
                for year in context.use_start_year..=stop_year {
                    if posix_covers_rest {
                        break;
                    }
                    // Assumption: Rules are returned in historical order, i.e. oldest
                    // to youngest. With this assumption, we assume that processing the
                    // rules in order should return a valid set of transitions that do
                    // not need to be filtered beyond checking it is within the bounds
                    // of the UNTIL datetime.
                    let mut rules_for_year = rules.rules_for_year(year);

                    rules_for_year.sort_by(|r1, r2| {
                        let r1_time = r1.transition_time_for_year(
                            year,
                            &zone_line.std_offset,
                            &Time::default(),
                        );
                        let r2_time = r2.transition_time_for_year(
                            year,
                            &zone_line.std_offset,
                            &Time::default(),
                        );
                        r1_time.cmp(&r2_time)
                    });

                    // NOTE: we can consume this vec as it is a clone.
                    for rule in rules_for_year {
                        let transition_time = rule.transition_time_for_year(
                            year,
                            &zone_line.std_offset,
                            &context.saving,
                        );
                        let offset = zone_line.std_offset.as_secs() + rule.save.as_secs();
                        let format =
                            zone_line
                                .format
                                .format(offset, rule.letter.as_deref(), rule.is_dst());
                        let within_range = (context.use_start..i64::MAX).contains(&transition_time);
                        let is_different_rule =
                            offset != context.previous_offset || format != context.previous_format;
                        if within_range && is_different_rule {
                            // A rule with no TO year runs to max, so it is one the
                            // POSIX string encodes. It only ends the explicit list
                            // once no rule that ends can still fire.
                            let runs_to_max = rule.to_year_to_u16().is_none();
                            let after_finite_rules =
                                last_finite_rule_time.is_none_or(|last| transition_time > last);
                            let offset = zone_line.std_offset.as_secs() + rule.save.as_secs();
                            let format = zone_line.format.format(
                                offset,
                                rule.letter.as_deref(),
                                rule.is_dst(),
                            );
                            let transition = Transition {
                                at_time: transition_time,
                                offset,
                                dst: rule.is_dst(),
                                savings: rule.save,
                                letter: rule.letter,
                                time_type: rule.at.time_kind(),
                                format,
                            };
                            transitions.insert(transition, MergeEligibility::Pinned);
                            context.update_previous_transition(zone_line, transitions.last());
                            if runs_to_max && after_finite_rules {
                                posix_covers_rest = true;
                                break;
                            }
                        }
                    }
                }

                // RFC 9636 §3.3: if no rule fires after the final line's boundary,
                // keep it so the footer starts there (America/Ojinaga, 2022-11-30).
                let last_is_boundary = boundary.is_some_and(|(boundary_time, _)| {
                    transitions.last().map(|t| t.at_time) == Some(boundary_time)
                });
                if last_is_boundary {
                    transitions.pin_last();
                }
            }
        }
        let posix_time_zone = self.get_posix_time_zone();
        CompiledTransitions {
            initial_record,
            transitions: transitions.merge(),
            posix_time_zone,
        }
    }

    /// Builds the transition a zone line's boundary produces, along with the
    /// provenance the merge and POSIX-handover steps need.
    pub(crate) fn handle_zone_line_transition(
        &self,
        zone_line: &ZoneEntry,
        context: &mut ZoneBuildContext,
    ) -> ZoneLineBoundary {
        match &zone_line.rule {
            // If the zone line has no identifier, then it is a standard
            // transition. Return the transition value
            RuleIdentifier::None => {
                let offset = zone_line.std_offset.as_secs();
                let transition = Transition {
                    at_time: context.use_start,
                    offset,
                    dst: false,
                    savings: Time::default(),
                    letter: None,
                    time_type: context.start_kind,
                    format: zone_line.format.format(offset, None, false),
                };
                ZoneLineBoundary::collapsible(transition)
            }
            // If the zone line has a numeric identifier, then it is a savings
            // transition. Return the transition
            RuleIdentifier::Numeric(t) => {
                let offset = zone_line.std_offset.as_secs() + t.as_secs();
                let transition = Transition {
                    at_time: context.use_start,
                    offset,
                    dst: true,
                    savings: *t,
                    letter: None,
                    time_type: context.start_kind,
                    format: zone_line.format.format(offset, None, true),
                };
                ZoneLineBoundary::collapsible(transition)
            }
            // The Rule is named, so we need to resolve the rule.
            RuleIdentifier::Named(identifier) => {
                let rules = self
                    .associates
                    .get(identifier)
                    .expect("rules were not associated.");
                // This is not a first transition so we need to know what the active rule
                // is when the transition occurs.
                let mut rules_for_year = rules.rules_for_year(context.use_start_year);
                // Sort rules to be properly in order for the year based on the approximate
                // transition time in that year.
                rules_for_year.sort_by(|r1, r2| {
                    let r1_time = r1.transition_time_for_year(
                        context.use_start_year,
                        &zone_line.std_offset,
                        &Time::default(),
                    );
                    let r2_time = r2.transition_time_for_year(
                        context.use_start_year,
                        &zone_line.std_offset,
                        &Time::default(),
                    );
                    r1_time.cmp(&r2_time)
                });
                let mut index = None;
                let mut coincides_with_rule = false;
                // Previous zone's stdoff, to catch rules firing at the boundary
                // under the old stdoff when the stdoff changes.
                let prev_std_offset =
                    Time::from_seconds(context.previous_offset - context.saving.as_secs());

                for (i, rule) in rules_for_year.iter().enumerate() {
                    // We make a guess for the savings value.
                    //
                    // We could use the context savings for the previous, but that
                    // would be applying a savings value from a different Rule to
                    // the current rule.
                    //
                    // The primary issue is that without backtracking to year - 1.
                    // The current savings value is unknown.
                    let savings = rules_for_year
                        .get(i.wrapping_sub(1))
                        .map_or(context.saving, |r| r.save);
                    let imprecise_transition_time = rule.transition_time_for_year(
                        context.use_start_year,
                        &zone_line.std_offset,
                        &savings,
                    );
                    // Also probe with the previous zone's effective stdoff: a rule
                    // that fires at the exact boundary in old-zone context will be
                    // seen as firing *after* the boundary in new-zone context when
                    // the stdoff decreases (old - new > 0).
                    let prev_zone_transition_time = rule.transition_time_for_year(
                        context.use_start_year,
                        &prev_std_offset,
                        &context.saving,
                    );
                    if imprecise_transition_time <= context.use_start
                        || prev_zone_transition_time <= context.use_start
                    {
                        index = Some(i);
                    }
                    // A rule transition landing exactly on `use_start` means this
                    // boundary IS that rule's transition, so it must survive the
                    // merge even if its state matches the previous transition.
                    if imprecise_transition_time == context.use_start {
                        coincides_with_rule = true;
                    }
                }
                let eligibility = if coincides_with_rule {
                    MergeEligibility::Pinned
                } else {
                    MergeEligibility::Eligible
                };

                if let Some(active_rule) = rules_for_year.get(index.unwrap_or(rules_for_year.len()))
                {
                    let offset = zone_line.std_offset.as_secs() + active_rule.save.as_secs();
                    let format = zone_line.format.format(
                        offset,
                        active_rule.letter.as_deref(),
                        active_rule.is_dst(),
                    );
                    let transition = Transition {
                        at_time: context.use_start,
                        offset,
                        dst: active_rule.is_dst(),
                        letter: active_rule.letter.clone(),
                        savings: active_rule.save,
                        format,
                        time_type: context.start_kind,
                    };
                    ZoneLineBoundary {
                        transition,
                        eligibility,
                    }
                } else {
                    // We have a transition that is occuring before any Rules have
                    // occurred in the year.
                    //
                    // The wording in how-to is slightly ambiguous, but has been quoted
                    // elsewhere in this code:
                    //
                    // > - If at least one transition has happened, use the SAVE
                    // > and LETTER data from the most recent.
                    // > - If switching to a named rule before any transition has happened,
                    // > assume standard time (SAVE zero), and use the LETTER data
                    // > from the earliest transition with a SAVE of zero.
                    //
                    // This is especially important in this scenario. If we are able to find
                    // a last active rule, then we use data from that rule. If not, we assume
                    // a SAVE of zero and search for an intial transition letter.
                    let rule = rules
                        .search_last_active_rule(context.use_start)
                        .unwrap_or_else(|| rules.initial_rule());
                    let (savings, letter, dst) = (rule.save, rule.letter.clone(), rule.is_dst());
                    let offset = zone_line.std_offset.as_secs() + savings.as_secs();
                    let format = zone_line.format.format(offset, letter.as_deref(), false);
                    let transition = Transition {
                        at_time: context.use_start,
                        offset,
                        dst,
                        letter: letter.clone(),
                        savings,
                        format,
                        time_type: context.start_kind,
                    };
                    ZoneLineBoundary {
                        transition,
                        eligibility,
                    }
                }
            }
        }
    }
}

/// The transition a zone line's boundary produces, plus the provenance needed
/// to merge it and to place the POSIX handover.
pub(crate) struct ZoneLineBoundary {
    pub(crate) transition: Transition,
    pub(crate) eligibility: MergeEligibility,
}

impl ZoneLineBoundary {
    /// A boundary with no rules behind it, so nothing pins it against the merge.
    fn collapsible(transition: Transition) -> Self {
        Self {
            transition,
            eligibility: MergeEligibility::Eligible,
        }
    }
}

impl ZoneRecord {
    /// Parses a `ZoneTable` starting from the provided Zone line and
    /// ending on the final continuation line.
    pub fn parse_full_table(
        lines: &mut Peekable<Lines<'_>>,
        ctx: &mut LineParseContext,
    ) -> Result<(String, Self), ZoneInfoParseError> {
        ctx.enter("zone table");
        let mut table = Vec::default();
        ctx.line_number += 1;
        let header = lines
            .next()
            .ok_or(ZoneInfoParseError::unexpected_eol(ctx))?;
        let (identifier, entry) = Self::parse_header_line(header, ctx)?;
        let has_continuation_lines = entry.date.is_some();
        table.push(entry);
        if has_continuation_lines {
            #[allow(clippy::while_let_on_iterator)]
            while let Some(line) = lines.next() {
                let cleaned_line = remove_comments(line);
                if cleaned_line.trim().is_empty() {
                    ctx.line_number += 1;
                    continue;
                }
                let entry = ZoneEntry::try_from_str(cleaned_line, ctx)?;
                let last_row = entry.date.is_none();
                table.push(entry);
                ctx.line_number += 1;
                if last_row {
                    break;
                }
            }
        }

        ctx.exit();
        Ok((
            identifier,
            Self {
                entries: table,
                associates: HashMap::default(),
            },
        ))
    }

    /// Parse a header line, i.e. the first zone record line.
    pub fn parse_header_line(
        header_line: &str,
        ctx: &mut LineParseContext,
    ) -> Result<(String, ZoneEntry), ZoneInfoParseError> {
        ctx.enter("zone header");
        let cleaned = remove_comments(header_line);
        let mut splits = cleaned.split_ascii_whitespace();
        if splits.next() != Some("Zone") {
            return Err(ZoneInfoParseError::InvalidZoneHeader(ctx.line_number));
        }
        let identifier = splits
            .next()
            .ok_or(ZoneInfoParseError::MissingIdentifier(ctx.line_number))?;

        let zone_str = splits.collect::<Vec<&str>>().join(" \t");
        let entry = ZoneEntry::try_from_str(&zone_str, ctx)?;
        ctx.exit();
        Ok((identifier.to_owned(), entry))
    }
}

#[cfg(test)]
mod tests {
    use alloc::borrow::ToOwned;
    use alloc::string::String;

    use crate::{
        parser::{LineParseContext, TryFromStr},
        types::{
            rule::DayOfMonth,
            zone::{AbbreviationFormat, Date, RuleIdentifier, UntilDateTime},
            Month, QualifiedTime, Sign, Time,
        },
    };

    use super::{ZoneEntry, ZoneRecord};

    const CHICAGO: &str = r#"Zone America/Chicago	-5:50:36 -	LMT	1883 Nov 18 18:00u
                    -6:00	US	C%sT	1920
                    -6:00	Chicago	C%sT	1936 Mar  1  2:00
                    -5:00	-	EST	1936 Nov 15  2:00
                    -6:00	Chicago	C%sT	1942
                    -6:00	US	C%sT	1946
                    -6:00	Chicago	C%sT	1967
                    -6:00	US	C%sT"#;

    fn parse_chicago() -> (String, ZoneRecord) {
        let mut lines = CHICAGO.lines().peekable();
        let mut ctx = LineParseContext::default();
        ZoneRecord::parse_full_table(&mut lines, &mut ctx).unwrap()
    }

    #[test]
    fn chicago_table() {
        let (ident, table) = parse_chicago();
        assert_eq!(ident, "America/Chicago");
        let mut table_iter = table.into_iter();
        assert_eq!(
            table_iter.next(),
            Some(ZoneEntry {
                std_offset: Time {
                    sign: Sign::Negative,
                    hour: 5,
                    minute: 50,
                    second: 36,
                },
                rule: RuleIdentifier::None,
                format: AbbreviationFormat::String("LMT".to_owned()),
                date: Some(UntilDateTime {
                    date: Date {
                        year: 1883,
                        month: Month::Nov,
                        day: DayOfMonth::Day(18),
                    },
                    time: QualifiedTime::Universal(Time {
                        sign: Sign::Positive,
                        hour: 18,
                        minute: 0,
                        second: 0
                    })
                })
            })
        );
    }

    #[test]
    fn time_parse() {
        let time = "-5:50:36";
        let result = Time::try_from_str(time, &mut LineParseContext::default()).unwrap();
        assert_eq!(
            result,
            Time {
                sign: Sign::Negative,
                hour: 5,
                minute: 50,
                second: 36,
            }
        );
    }

    // `CST6CDT` from tzdata's `backward` (since 2026d): a single zone line
    // whose rules fire from the beginning of time.
    const CST6CDT: &str = r#"Rule	USback	1918	1919	-	Mar	lastSun	2:00	1:00	D
Rule	USback	1918	1919	-	Oct	lastSun	2:00	0	S
Rule	USback	1942	only	-	Feb	9	2:00	1:00	D
Rule	USback	1945	only	-	Aug	14	23:00u	1:00	D
Rule	USback	1945	only	-	Sep	30	2:00	0	S
Rule	USback	1967	2006	-	Oct	lastSun	2:00	0	S
Rule	USback	1967	1973	-	Apr	lastSun	2:00	1:00	D
Rule	USback	1974	only	-	Jan	6	2:00	1:00	D
Rule	USback	1975	only	-	Feb	lastSun	2:00	1:00	D
Rule	USback	1976	1986	-	Apr	lastSun	2:00	1:00	D
Rule	USback	1987	2006	-	Apr	Sun>=1	2:00	1:00	D
Rule	USback	2007	max	-	Mar	Sun>=8	2:00	1:00	D
Rule	USback	2007	max	-	Nov	Sun>=1	2:00	0	S
Zone	CST6CDT		 -6:00	USback	C%sT"#;

    // `America/Ojinaga`'s last lines, simplified to current US rules: a `CST`
    // line ends 2022-11-30, after US DST has already ended that year.
    const OJINAGA_TAIL: &str = r#"Rule	US	2007	max	-	Mar	Sun>=8	2:00	1:00	D
Rule	US	2007	max	-	Nov	Sun>=1	2:00	0	S
Zone America/Ojinaga	-7:00	US	M%sT	2022 Oct 30  2:00
			-6:00	-	CST	2022 Nov 30  0:00
			-6:00	US	C%sT"#;

    fn compile(src: &str, identifier: &str) -> crate::compiler::CompiledTransitions {
        let data = crate::ZoneInfoData::from_zoneinfo_file(src).unwrap();
        crate::ZoneInfoCompiler::new(data).build_zone(identifier)
    }

    #[test]
    fn rule_based_first_line_fires_its_rules() {
        let compiled = compile(CST6CDT, "CST6CDT");
        assert_eq!(compiled.initial_record.designation, "CST");

        let transitions: alloc::vec::Vec<_> = compiled.transitions.iter().collect();
        // 1918-03-31 02:00 CST
        assert_eq!(transitions[0].at_time, -1_633_276_800);
        assert_eq!((transitions[0].offset, transitions[0].dst), (-18_000, true));
        assert_eq!(transitions[0].format, "CDT");

        // Federal rules had no DST in 1950, unlike Chicago's local rules.
        let mid_1950 = -615_211_200; // 1950-07-01 12:00 UTC
        let in_effect = transitions.iter().rfind(|t| t.at_time <= mid_1950).unwrap();
        assert_eq!(
            (in_effect.offset, in_effect.format.as_str()),
            (-21_600, "CST")
        );
    }

    #[test]
    fn final_line_boundary_anchors_the_footer() {
        let compiled = compile(OJINAGA_TAIL, "America/Ojinaga");
        // Without this no-op boundary the footer would start at 2022-10-30 and
        // put the zone on CDT until 2022-11-06.
        let last = compiled.transitions.iter().last().unwrap();
        assert_eq!(last.at_time, 1_669_788_000); // 2022-11-30 00:00 CST
        assert_eq!((last.offset, last.dst), (-21_600, false));
    }

    #[test]
    fn dst_only_rules_match_zic() {
        // zic: EDT all along, footer "XXX3EDT4,0/0,J365/23".
        let src =
            "Rule\tX\t2000\tmax\t-\tMar\tSun>=8\t2:00\t1:00\tD\nZone\tTest/NoSave0\t-5:00\tX\tE%sT";
        let compiled = compile(src, "Test/NoSave0");
        assert_eq!(
            (
                compiled.initial_record.offset,
                compiled.initial_record.designation.as_str()
            ),
            (-14_400, "EDT")
        );
        assert!(compiled.transitions.is_empty());
        assert_eq!(
            compiled.posix_time_zone.to_string(),
            Ok("XXX3EDT4,0/0,J365/23".into())
        );
    }
}
