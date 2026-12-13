"""Materialize the score as data. No imports from the rendering engine."""
RATE = 48000
Q = 28800  # 100 BPM
FRAMES = 36*Q


def curve(*points):
    return dict(mode="linear", points=[[round(t*Q), v] for t, v in points])


def score(variant):
    if variant not in ("sparse", "woven", "answer"):
        raise ValueError(variant)
    chords = [
        (38, [57, 60, 64, 65]), (34, [53, 57, 60, 62]),
        (31, [53, 57, 58, 62]), (33, [52, 55, 58, 61]),
        (38, [53, 57, 60, 64]), (41, [55, 57, 60, 64]),
        (34, [53, 57, 60, 65]), (38, [50, 57, 62, 64]),
    ]
    keys, beds, kicks, low, air = [], [], [], [], []
    for bar, (root, notes) in enumerate(chords):
        start = 4*bar*Q
        beds.append(dict(frame=start, notes=notes, rotation=bar))
        figure = [0, 2, 3, 1, 2, 0, 3]
        for j, beat in enumerate([0, .75, 1.5, 1.77, 2.5, 3, 3.5]):
            if (bar == 7 and j > 2) or (variant == "sparse" and j in (1, 3, 5)):
                continue
            k = (figure[j]+bar%2) % 4
            high = j in (2, 4) or (variant == "answer" and bar in (3, 6))
            keys.append(dict(frame=start+round(beat*Q), note=notes[k]+12*(1+int(high)),
                             velocity=[.82,.46,.78,.36,.58,.69,.49][j]))
            if variant == "answer" and bar in (2, 4, 5) and j in (0, 2, 5):
                keys.append(dict(frame=start+round((beat+.265)*Q), note=notes[(k+1)%4]+12,
                                 velocity=.39))
        pattern = [0] if bar in (0, 7) else [0, 1.55, 2.5, 3.75]
        for j, beat in enumerate(pattern):
            i = start+round(beat*Q)
            if bar != 0:
                kicks.append(dict(frame=i, velocity=[1, .62, .91, .4][j]))
            if j != 3:
                low.append(dict(frame=i, note=root+12*int(j == 1), length=round(Q*[1.4,.6,1.2][j])))
        if bar in (0, 7):
            continue
        for k in range(16):
            if k%4 == 0 and k not in (4, 12):
                continue
            rim = k in (4, 12)
            air.append(dict(frame=start+round(Q*(k/4+.027*(k%2))), rim=rim,
                            velocity=1 if rim else [.34, .71, .28][k%4-1],
                            decay=30 if k%8 == 6 else 98))

    def synth(fn, events, **fields):
        return dict(op="python", source="instruments.py", function=fn, events=events, **fields)

    def fx(fn, inputs, **fields):
        return dict(op="python", source="space.py", function=fn, inputs=inputs, **fields)

    nodes = {
        "tines": synth("strike", keys, automation={"hardness": curve((0,.19),(18,.94),(31,.24))}),
        "quad": synth("bloom", beds),
        "pad": fx("orbit", {"quad":"quad"}, automation={"move":curve((0,0),(14,1),(29,.18))}),
        "low": synth("bass", low),
        "kick": synth("drum", kicks),
        "brushes": synth("air", air),
        "send": dict(op="mix", inputs={"a":"tines","b":"pad","c":"brushes"},
                     params={"a":.29,"b":.023,"c":.072}),
        "space": fx("reflections", {"send":"send"}),
        "harmony": dict(op="mix", inputs={"bell":"tines","pad":"pad","bass":"low","fx":"space"},
                        params={"bell":.29,"pad":.048,"bass":.35,"fx":.53}),
        "duck": fx("pump", {"trigger":"kick","music":"harmony"},
                   automation={"depth":curve((0,.2),(8,.63),(24,.76),(32,.25))}),
        "sum": dict(op="mix", inputs={"dry":"duck","k":"kick","h":"brushes"},
                    params={"k":.62,"h":.17}),
        "print": dict(op="mix", inputs={"out":"sum"},
                      automation={"out":curve((0,1.4),(31,1.4),(35.99,0))}),
    }
    return dict(version=1, rate=RATE, frames=FRAMES, seed=374, output="print", nodes=nodes,
                metadata={"title":"Glass Orchard","variation":variant})
