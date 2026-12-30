//! Benchmarks for `Calendar` and `PlainDate` operations across ISO, Gregorian-derived,
//! and non-Gregorian calendars.

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use temporal::fields::CalendarFields;
use temporal::options::{DifferenceSettings, Overflow, Unit};
use temporal::{Calendar, Duration, PlainDate};

fn make_dates(start_year: i32, calendar: Calendar) -> Vec<PlainDate> {
    let mut current = PlainDate::try_new(start_year, 1, 15, calendar).expect("valid start date");
    let step = Duration::new(0, 0, 0, 47, 0, 0, 0, 0, 0, 0).expect("valid duration");
    let mut out = Vec::with_capacity(64);
    for _ in 0..64 {
        out.push(current.clone());
        current = current.add(&step, None).expect("step stays in range");
    }
    out
}

fn calendar_getters(c: &mut Criterion) {
    let iso = make_dates(2020, Calendar::ISO);
    let gregory = make_dates(2020, Calendar::GREGORIAN);
    let gregory_extreme = make_dates(200_000, Calendar::GREGORIAN);
    let japanese = make_dates(2020, Calendar::JAPANESE);
    let hebrew = make_dates(2020, Calendar::HEBREW);
    let chinese = make_dates(2020, Calendar::CHINESE);

    let mut group = c.benchmark_group("calendar_getters");
    group.bench_function("iso8601_doy_month_code", |b| {
        b.iter(|| {
            for d in &iso {
                let d = black_box(d);
                black_box((d.month_code(), d.day_of_year()));
            }
        })
    });
    group.bench_function("gregory", |b| {
        b.iter(|| {
            for d in &gregory {
                let d = black_box(d);
                black_box((d.year(), d.month(), d.day(), d.day_of_year()));
            }
        })
    });
    group.bench_function("gregory_extreme_year", |b| {
        b.iter(|| {
            for d in &gregory_extreme {
                let d = black_box(d);
                black_box((d.year(), d.month(), d.day(), d.day_of_year()));
            }
        })
    });
    group.bench_function("japanese", |b| {
        b.iter(|| {
            for d in &japanese {
                let d = black_box(d);
                black_box((d.era(), d.era_year(), d.year(), d.day_of_year()));
            }
        })
    });
    group.bench_function("hebrew", |b| {
        b.iter(|| {
            for d in &hebrew {
                let d = black_box(d);
                black_box((d.year(), d.month_code(), d.day(), d.day_of_year()));
            }
        })
    });
    group.bench_function("chinese", |b| {
        b.iter(|| {
            for d in &chinese {
                let d = black_box(d);
                black_box((d.year(), d.month_code(), d.day()));
            }
        })
    });
    group.finish();
}

fn fields_for(dates: &[PlainDate]) -> Vec<CalendarFields> {
    dates
        .iter()
        .map(|d| CalendarFields {
            year: Some(d.year()),
            month_code: Some(d.month_code()),
            day: Some(d.day()),
            ..Default::default()
        })
        .collect()
}

fn calendar_from_fields(c: &mut Criterion) {
    let cases: [(&str, Calendar, Vec<CalendarFields>); 5] = [
        (
            "gregory",
            Calendar::GREGORIAN,
            fields_for(&make_dates(2020, Calendar::GREGORIAN)),
        ),
        (
            "gregory_extreme_year",
            Calendar::GREGORIAN,
            fields_for(&make_dates(200_000, Calendar::GREGORIAN)),
        ),
        (
            "japanese",
            Calendar::JAPANESE,
            fields_for(&make_dates(2020, Calendar::JAPANESE)),
        ),
        (
            "hebrew",
            Calendar::HEBREW,
            fields_for(&make_dates(2020, Calendar::HEBREW)),
        ),
        (
            "chinese",
            Calendar::CHINESE,
            fields_for(&make_dates(2020, Calendar::CHINESE)),
        ),
    ];

    let mut group = c.benchmark_group("calendar_from_fields");
    for (name, cal, fields) in &cases {
        group.bench_function(*name, |b| {
            b.iter(|| {
                for f in fields {
                    black_box(
                        cal.date_from_fields(black_box(f.clone()), Overflow::Constrain)
                            .unwrap(),
                    );
                }
            })
        });
    }
    group.finish();
}

fn calendar_add(c: &mut Criterion) {
    let dur = Duration::new(1, 2, 0, 3, 0, 0, 0, 0, 0, 0).expect("valid duration");
    let cases = [
        ("gregory", make_dates(2020, Calendar::GREGORIAN)),
        (
            "gregory_extreme_year",
            make_dates(200_000, Calendar::GREGORIAN),
        ),
        ("hebrew", make_dates(2020, Calendar::HEBREW)),
        ("chinese", make_dates(2020, Calendar::CHINESE)),
    ];

    let mut group = c.benchmark_group("calendar_add");
    for (name, dates) in &cases {
        group.bench_function(*name, |b| {
            b.iter(|| {
                for d in dates {
                    black_box(black_box(d).add(black_box(&dur), None).unwrap());
                }
            })
        });
    }
    group.finish();
}

fn calendar_until(c: &mut Criterion) {
    let mut settings = DifferenceSettings::default();
    settings.largest_unit = Some(Unit::Year);
    let cases = [
        (
            "gregory",
            make_dates(2020, Calendar::GREGORIAN),
            make_dates(2025, Calendar::GREGORIAN),
        ),
        (
            "hebrew",
            make_dates(2020, Calendar::HEBREW),
            make_dates(2025, Calendar::HEBREW),
        ),
        (
            "chinese",
            make_dates(2020, Calendar::CHINESE),
            make_dates(2025, Calendar::CHINESE),
        ),
    ];

    let mut group = c.benchmark_group("calendar_until");
    for (name, starts, ends) in &cases {
        group.bench_function(*name, |b| {
            b.iter(|| {
                for (a, other) in starts.iter().zip(ends.iter()) {
                    black_box(black_box(a).until(black_box(other), settings).unwrap());
                }
            })
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    calendar_getters,
    calendar_from_fields,
    calendar_add,
    calendar_until
);
criterion_main!(benches);
