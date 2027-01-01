#include <stdio.h>

#include "arena.h"
#include "other.h"

static int failures;

#define CHECK(holds)                                        \
    do {                                                    \
        if (!(holds)) {                                     \
            printf("line %d: %s\n", __LINE__, #holds);      \
            failures++;                                     \
        }                                                   \
    } while (0)
#define IS(status, call) CHECK((call) == ARENA_STATUS_##status)

static int holds(const arena_round_t *state, int32_t phase, int32_t ticks, int32_t score) {
    arena_round_fields_t got;
    return arena_round_fields(state, &got) == ARENA_STATUS_OK && got.phase == phase && got.ticks == ticks &&
           got.score == score;
}

/* A call that is refused gives no state, and keeps none. */
#define REFUSED(status, call)                     \
    do {                                          \
        int64_t before = arena_live();            \
        none.id = 7;                              \
        IS(status, call);                         \
        CHECK(none.id == 0);                      \
        CHECK(arena_live() == before);            \
    } while (0)

int main(void) {
    arena_round_t none, ready, saved, ended, playing, one, hit, two, full, over, lost;
    arena_door_t door, opened;
    int32_t number;
    uint8_t won;
    CHECK(arena_live() == 0);

    IS(OK, arena_clamp(12, &number));
    CHECK(number == 10);

    /* Inits, and one whose `requires` is broken. */
    IS(OK, arena_round_start(&ready));
    CHECK(holds(&ready, ARENA_PHASE_READY, 0, 0));
    IS(OK, arena_round_resume(2, &saved));
    IS(OK, arena_round_tick(&saved, &ended));
    CHECK(holds(&ended, ARENA_PHASE_OVER, 3, 0));
    REFUSED(REQUIRES, arena_round_resume(3, &none));
    REFUSED(RANGE, arena_round_resume(INT64_C(4294967297), &none)); /* 1, if cut to 32 bits */

    /* An event refused leaves its state usable. */
    REFUSED(REQUIRES, arena_round_tick(&ready, &none));
    IS(OK, arena_round_begin(&ready, &playing));
    CHECK(holds(&playing, ARENA_PHASE_PLAYING, 0, 0));
    REFUSED(REQUIRES, arena_round_hit(&playing, 5, &none)); /* before the first tick */
    IS(OK, arena_round_tick(&playing, &one));
    REFUSED(REQUIRES, arena_round_hit(&one, 0, &none));
    REFUSED(REQUIRES, arena_round_hit(&one, 11, &none));
    REFUSED(RANGE, arena_round_hit(&one, INT64_C(4294967297), &none));

    /* Two branches from one state, which neither changes. */
    IS(OK, arena_round_hit(&one, 10, &hit));
    IS(OK, arena_round_tick(&one, &two));
    CHECK(holds(&hit, ARENA_PHASE_PLAYING, 1, 10));
    CHECK(holds(&two, ARENA_PHASE_PLAYING, 2, 0));
    CHECK(holds(&one, ARENA_PHASE_PLAYING, 1, 0));
    CHECK(hit.id != two.id && hit.id != one.id && two.id != one.id);

    /* A `requires` that depends on all the steps before. */
    full = hit;
    for (int n = 2; n <= 10; n++) {
        arena_round_t next;
        IS(OK, arena_round_hit(&full, 10, &next));
        if (n > 2) IS(OK, arena_round_release(&full));
        full = next;
    }
    CHECK(holds(&full, ARENA_PHASE_PLAYING, 1, 100));
    REFUSED(REQUIRES, arena_round_hit(&full, 1, &none));

    /* Observers, and one whose `requires` is broken. */
    number = 7;
    IS(REQUIRES, arena_round_final_score(&hit, 5, &number));
    CHECK(number == 0);
    arena_round_t second;
    IS(OK, arena_round_tick(&hit, &second));
    IS(OK, arena_round_tick(&second, &over));
    CHECK(holds(&over, ARENA_PHASE_OVER, 3, 10));
    IS(OK, arena_round_won(&over, &won));
    CHECK(won == 1);
    IS(OK, arena_round_won(&hit, &won));
    CHECK(won == 0);
    IS(OK, arena_round_final_score(&over, 5, &number));
    CHECK(number == 15);
    IS(REQUIRES, arena_round_final_score(&over, 6, &number));
    REFUSED(REQUIRES, arena_round_tick(&over, &none));

    /* Pointers. A state can't be written over itself, and isn't lost. */
    REFUSED(POINTER, arena_round_tick(NULL, &none));
    IS(POINTER, arena_round_tick(&one, NULL));
    arena_round_t same = one;
    IS(POINTER, arena_round_tick(&same, &same));
    CHECK(same.id == one.id);
    IS(POINTER, arena_round_fields(&one, NULL));
    IS(POINTER, arena_round_release(NULL));

    /* Released, by any copy, before the states made from it. */
    arena_round_t copy = one;
    IS(OK, arena_round_release(&one));
    REFUSED(STALE, arena_round_tick(&one, &none));
    REFUSED(STALE, arena_round_tick(&copy, &none));
    IS(STALE, arena_round_release(&copy));
    CHECK(holds(&two, ARENA_PHASE_PLAYING, 2, 0));
    /* Still refused once newer states exist. */
    IS(OK, arena_round_start(&lost));
    REFUSED(STALE, arena_round_tick(&one, &none));

    /* No state, and one never given. */
    arena_round_t zero = {0}, never = {lost.id + (UINT64_C(1) << 40)};
    REFUSED(STALE, arena_round_tick(&zero, &none));
    IS(OK, arena_round_release(&zero));
    REFUSED(STALE, arena_round_tick(&never, &none));
    IS(STALE, arena_round_release(&never));

    /* Another machine's, which stays usable. */
    IS(OK, arena_door_shut(&door));
    arena_round_t wrong = {door.id};
    REFUSED(MACHINE, arena_round_tick(&wrong, &none));
    IS(MACHINE, arena_round_release(&wrong));
    IS(OK, arena_door_toggle(&door, &opened));

    arena_door_fields_t fields;
    IS(OK, arena_door_fields(&opened, &fields));
    CHECK(fields.is_open == 1);

    /* Another library's. */
    other_round_t theirs, foreign = {ready.id}, got;
    CHECK(other_round_start(&theirs) == OTHER_STATUS_OK);
    CHECK(other_round_begin(&foreign, &got) == OTHER_STATUS_STALE);
    CHECK(theirs.id != ready.id);
    CHECK(other_round_release(&theirs) == OTHER_STATUS_OK);
    CHECK(other_live() == 0);

    IS(OK, arena_door_release(&opened));
    IS(OK, arena_door_release(&door));
    arena_round_t rest[] = {over, second, full, two, hit, playing, ready, saved, ended};
    for (size_t n = 0; n < sizeof rest / sizeof rest[0]; n++) IS(OK, arena_round_release(&rest[n]));
    CHECK(arena_live() == 1);
    IS(OK, arena_round_release(&lost));
    CHECK(arena_live() == 0);
    return failures != 0;
}
