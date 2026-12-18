"""Records what the Python keymapper (v1.4.0) sends for a scripted input
sequence, so the Rust port can be checked against it touch for touch.

    python3 tools/mapper_trace.py > tests/fixtures/mapper_trace.json

(keymapper.py is the Python version, kept in python/ for this.)
"""
import json, os, random, sys
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
from keymapper import KeyMapper, load_keymap

random.seed(7)
km_path = os.path.join(os.path.dirname(__file__), "..", "keymaps", "codm_mp.json")
script = [("size", 2460, 1080)]
t = 0.0
keys = ["w", "a", "s", "d", "mouse_left", "mouse_right", "space", "left ctrl", "r", "1", "wheel_up", "tab", "escape"]
held = set()
for i in range(1500):
    t += random.choice([0.001, 0.004, 0.008, 0.011, 0.02, 0.3, 1.2]) if i % 50 else 1.5
    r = random.random()
    if r < 0.55:
        script.append(("motion", round(random.gauss(0, 40), 1), round(random.gauss(0, 25), 1), round(t, 4)))
    elif r < 0.8:
        k = random.choice(keys)
        if k in held:
            held.discard(k); script.append(("up", k))
        else:
            held.add(k); script.append(("down", k))
    else:
        script.append(("tick", round(t, 4)))
    if i == 700:
        script.append(("size", 1920, 843))
        held.clear()

out = []
m = KeyMapper(load_keymap(km_path), lambda a, pid, x, y: out.append([a, pid, round(x, 3), round(y, 3)]))
steps = []
for s in script:
    out.clear()
    res = None
    if s[0] == "size":
        m.set_size(s[1], s[2])
    elif s[0] == "motion":
        m.mouse_motion(s[1], s[2], now=s[3])
    elif s[0] == "down":
        res = m.key_down(s[1]) == "free_mouse"
    elif s[0] == "up":
        m.key_up(s[1])
    elif s[0] == "tick":
        m.tick(s[1])
    steps.append({"op": list(s), "touches": list(out), "free_mouse": bool(res), "state": m.look_state})
json.dump({"keymap": "keymaps/codm_mp.json", "steps": steps}, sys.stdout)
