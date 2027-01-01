"""Check that generated Python handles own a state and reject the wrong machine."""
import gc
import sys

import arena

library = arena.Library(sys.argv[1])


def step():
    status, ready = library.round_start()
    assert status == arena.STATUS_OK
    assert library.round_tick(ready) == (arena.STATUS_REQUIRES, None)
    status, playing = library.round_begin(ready)
    assert status == arena.STATUS_OK
    status, one = library.round_tick(playing)
    assert status == arena.STATUS_OK
    status, hit = library.round_hit(one, 10)
    assert status == arena.STATUS_OK
    assert library.round_won(hit) == (arena.STATUS_OK, False)
    assert library.door_toggle(hit) == (arena.STATUS_TYPE, None)
    assert library.live() == 4
    assert library.round_release(one) == (arena.STATUS_OK, None)
    assert library.round_tick(one) == (arena.STATUS_STALE, None)
    assert library.round_won(hit) == (arena.STATUS_OK, False)
    assert library.live() == 3


step()
gc.collect()
assert library.live() == 0
