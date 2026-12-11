use zoneinfo_rs::{ZoneInfoCompiler, ZoneInfoData};

#[test]
fn posix_string_test() {
    let tzdata_dir = match std::env::var("TZDATA_DIR") {
        Ok(dir) => dir,
        Err(_) => {
            eprintln!("SKIP posix_string_test: TZDATA_DIR not set (run `mise run zoneinfo:test`)");
            return;
        }
    };

    let zoneinfo = ZoneInfoData::from_zoneinfo_directory(&tzdata_dir).unwrap();
    let mut zic = ZoneInfoCompiler::new(zoneinfo);

    let chicago_posix = zic.get_posix_time_zone("America/Chicago").unwrap();
    assert_eq!(
        chicago_posix.to_string(),
        Ok("CST6CDT,M3.2.0,M11.1.0".into())
    );

    let lord_howe_posix = zic.get_posix_time_zone("Australia/Lord_Howe").unwrap();
    assert_eq!(
        lord_howe_posix.to_string(),
        Ok("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0".into())
    );

    let troll_posix = zic.get_posix_time_zone("Antarctica/Troll").unwrap();
    assert_eq!(
        troll_posix.to_string(),
        Ok("<+00>0<+02>-2,M3.5.0/1,M10.5.0/3".into())
    );

    let dublin_posix = zic.get_posix_time_zone("Europe/Dublin").unwrap();
    assert_eq!(
        dublin_posix.to_string(),
        Ok("IST-1GMT0,M10.5.0,M3.5.0/1".into())
    );

    let minsk_posix = zic.get_posix_time_zone("Europe/Minsk").unwrap();
    assert_eq!(minsk_posix.to_string(), Ok("<+03>-3".into()));

    let moscow_posix = zic.get_posix_time_zone("Europe/Moscow").unwrap();
    assert_eq!(moscow_posix.to_string(), Ok("MSK-3".into()));

    let santiago_posix = zic.get_posix_time_zone("America/Santiago").unwrap();
    assert_eq!(
        santiago_posix.to_string(),
        Ok("<-04>4<-03>,M9.1.6/24,M4.1.6/24".into())
    );

    // Rules with standard-time AT fields (`2:00s`, `0:00s`): the DST end fires
    // during DST, so its wall-clock time includes the saving.
    let sydney_posix = zic.get_posix_time_zone("Australia/Sydney").unwrap();
    assert_eq!(
        sydney_posix.to_string(),
        Ok("AEST-10AEDT,M10.1.0,M4.1.0/3".into())
    );

    let havana_posix = zic.get_posix_time_zone("America/Havana").unwrap();
    assert_eq!(
        havana_posix.to_string(),
        Ok("CST5CDT,M3.2.0/0,M11.1.0/1".into())
    );

    // `1:00u` at -02 is -1:00 local.
    let nuuk_posix = zic.get_posix_time_zone("America/Nuuk").unwrap();
    assert_eq!(
        nuuk_posix.to_string(),
        Ok("<-02>2<-01>,M3.5.0/-1,M10.5.0/0".into())
    );
}
