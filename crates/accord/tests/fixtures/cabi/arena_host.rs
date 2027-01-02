mod arena;

fn main() {
    assert_eq!(arena::live(), 0);
    {
        let ready = arena::round_start().unwrap();
        assert_eq!(arena::round_tick(&ready).unwrap_err(), arena::STATUS_REQUIRES);
        let playing = arena::round_begin(&ready).unwrap();
        let one = arena::round_tick(&playing).unwrap();
        let hit = arena::round_hit(&one, 10).unwrap();
        assert_eq!(arena::round_fields(&one).unwrap().score, 0);
        assert_eq!(arena::round_fields(&hit).unwrap().score, 10);
        assert_eq!(arena::live(), 4);
    }
    assert_eq!(arena::live(), 0);
}
