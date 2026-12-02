# Xanadu prototype: tube amp + CRT scopes + Linux controller

Status: concept / pre-schematic. All figures are estimates; confirm tube-specific numbers
against the actual datasheets before committing to parts.

## Principles

1. **Hardware protects, the Pi enhances.** A Pi crash, reboot or unplugged ribbon must never
   damage a tube, burn a CRT phosphor or thump the speakers. Every protection has a hardware
   fallback; the Pi only adds sequencing finesse, monitoring and control.
2. **One mains transformer for all tube high voltage**, with low-voltage digital power from a
   separate, shielded supply.
3. **Analog display path.** The CRTs are real triggered-sweep scopes fed from the audio signal.
   The Pi sets parameters (timebase, intensity enable) but does not draw the trace.

## System

```
                     ┌──────────────────────── shielded digital bay ───────────────────────┐
 AirPlay/BT/AI ─► Pi 5 ──USB──► X-Fi DAC (L/R line) ──┬─► relay attenuator ─► EL84 PP amp ─► L/R speakers
                     │                                │
                     │                                └─► scope buffers ─► CRT L, CRT R (Y inputs)
                     │
                     ├─I2S─► HiFiBerry Amp2 (sub, DSP crossover <80 Hz) ─► sub amp / sub driver
                     │
                     ├─► album art display (between CRT L and CRT R; see open questions)
                     │
                     └─I2C/GPIO─► controller I/O board: relays, ADCs, timebase select, HV enable
                     └──────────────────────────────────────────────────────────────────────┘
```

Scopes tap **before** the volume attenuator so the trace size doesn't collapse at low
listening levels (a jumper can move the tap post-attenuator if that look is preferred).

## Power

| Rail | Source | Load (est.) | Notes |
|---|---|---|---|
| B+ ≈ 310–330 V DC | PT 250 VAC winding, SS bridge, CRC/choke filter | ~200 mA idle, ~250 mA peak | EL84 outputs (~160 mA), drivers (~10 mA), deflection amps (~17 mA) |
| +200 V (deflection) | Regulated down from B+ (MOSFET follower + zener string) | ~17 mA | Shared by the four deflection amps |
| −1 kV (CRT) | Cockcroft–Walton tripler off the same 250 VAC winding (peak ≈ 354 V × 3) | < 1 mA | Feeds both CRT cathodes + focus/intensity divider; bleeders mandatory |
| 6.3 V AC, ~4 A | PT heater winding, CT/hum-balance to ground | EL84 ×4 + 12AX7/12AT7 ×2 | Ground-referenced |
| 6.3 V AC, ~1–2 A, **isolated ≥ 3 kV** | Separate small transformer | 2 CRT heaters | CRT heater sits at cathode potential (−1 kV); never use the amp's heater winding |
| 20 V DC | External SMPS (as today) | Pi + HiFiBerry + relays | Existing stack; ±12 V for op-amps/comparators via isolated DC-DC |

Power transformer spec to source: 250 VAC @ ≥ 300 mA DC (SS bridge), 6.3 V CT @ 5 A,
electrostatic shield between primary and secondaries. Inrush limiter (NTC, bypassed by relay).

## Tube amplifier

Push-pull EL84, ~12 W/ch, fixed- or cathode-biased per channel:

- Input/driver: 12AX7 (or 12AT7) voltage amp + phase splitter (long-tail pair or cathodyne).
- Output: 2× EL84 per channel, ultralinear taps on the OPT.
- Bias monitoring: 1 Ω (fixed bias) or the cathode resistor (cathode bias) per EL84, sensed by
  the controller ADC → tube current per tube.
- Mute: relay shorting the attenuator output to ground (failsafe: muted when de-energised).

## CRT scopes (×2: L, R)

**Tubes:** two identical small electrostatic-deflection tubes, 3–3.5″ (or 7 cm), P1/P31
green (P7 for long natural persistence). Candidates: 3RP1/3KP1 family, DG7-32 (runs at ~500 V,
so a doubler would do), 6LO1I. Buy spares from the same batch; match tubes and mu-metal shields.

Per tube:

- **Electrode supply:** cathode at −1 kV; G1 (intensity) slightly below cathode; focus anode
  from a pot on the HV divider; final anode / deflection-plate average near the deflection amps'
  centre voltage (per datasheet, to avoid astigmatism). An astigmatism trim pot per tube.
- **Y deflection amp:** differential transistor pair (MPSA42 / MJE340 class, +200 V rail),
  ~47 kΩ collector loads (≈ 200 kHz bandwidth into plate capacitance), driving the plates
  push-pull. Swing needed: screen height × deflection factor (e.g. 6 cm × ~30 V/cm ≈ 180 V p-p
  across the pair); confirm per tube.
- **X sweep:** triggered ramp: comparator (LM393) on the buffered Y signal → rising-zero-cross
  trigger → constant-current ramp into a timing cap, reset by a discharge transistor; holdoff
  monostable; **auto mode** free-runs the sweep when no trigger arrives, so the beam never
  sits still. Same differential amp topology as Y.
- **Timebase:** analog switch (e.g. CD4053) selects timing caps under Pi control. Default
  ≈ 20 ms/sweep (matching the software scope).
- **Retrace blanking:** pulse capacitively coupled onto G1 (HV-rated coupling cap) with a DC
  restorer.
- **Sweep-loss protection (hardware):** a missing-pulse detector on the ramp reset drives an
  HV-rated reed relay that pulls G1 to cutoff. The beam is also held cut off from power-up
  until the sweep is running, independent of the Pi.
- **Shielding:** mu-metal can per tube; keep tubes away from the PT/OPTs and the sub magnet.

## Controller I/O (Pi I2C + GPIO)

| Function | Part | Notes |
|---|---|---|
| Relay/enable outputs | MCP23017 + ULN2803 | Heater, B+ (via inrush relay), mute, input select, CRT beam enable, timebase select |
| Volume | Relay-ladder attenuator (~6–8 bits) | Driven from a second MCP23017; motorised/encoder knob on the front |
| Monitoring ADC | 2× ADS1115 | 4× EL84 current, B+, −1 kV (via high-ratio divider), +200 V, heater V, NTC temps |
| Watchdog | Hardware (e.g. 555 missing-pulse) fed by a Pi GPIO heartbeat | Pi stalls → mute + blank, amp stays safe |

## Sequencing (software: future `xanadu-hw` service)

Power-up: heaters on (amp + CRT) → wait 30–45 s → B+ relay (−1 kV and +200 V follow) →
verify B+, HV and bias currents in range → sweeps running → enable beams → unmute.

Power-down: mute → blank beams → B+ off → (bleeders discharge) → heaters off.

Faults (bias out of range, B+/HV out of range, over-temperature, sweep loss): mute, blank, drop
B+, log. Hardware fallbacks cover B+ delay (RC timer relay), sweep loss and watchdog.

Software extras: tube-hour counters, bias drift warnings, per-tube current history.

## Cost estimate (stereo amp + 2 CRT scopes, new parts, prototype qty)

| Section | Budget | Mid |
|---|---|---|
| Tube amp (EL84 PP stereo, from the earlier estimate) | $355–545 | $590–890 |
| Upsized PT (extra B+ current) + isolated CRT heater transformer | $40–70 | $70–120 |
| 2× CRT (NOS) + sockets | $50–135 | $100–200 |
| 2× mu-metal shields | $20–60 | $60–100 |
| HV tripler, divider, focus/intensity/astig pots, HV caps | $30–60 | $50–80 |
| 4× deflection amps + 2× sweep/trigger boards | $35–60 | $55–90 |
| 2× HV reed relays (blanking) | $20–40 | $40–60 |
| Controller I/O board (expanders, ADCs, relays, watchdog) | $40–80 | $60–100 |
| **Total** | **≈ $590–1,050** | **≈ $1,025–1,640** |

Excludes wood, test gear (dim-bulb tester, isolation transformer, HV-rated meter/probe) and the
sub amp/driver already on hand.

## Safety

- B+ (~330 V) and the CRT supply (−1 kV) are lethal and stored in capacitors: bleeders on every
  HV cap bank, HV section fully enclosed in the grounded metal deck, discharge before work.
- The CRT heater winding floats at −1 kV: insulation rated ≥ 3 kV, wired and labelled as HV.
- CRT necks are fragile; tubes implode if struck: mount in clamps, glass protected by bezel.
- Bring-up order: dim-bulb tester, then isolation transformer/Variac; one hand in pocket.

## Open questions

- CRT model (drives HV level and deflection swing).
- Album art between the two CRTs: a small square LCD, or a third CRT driven in X/Y mode
  showing the cover vectorised to line art (stereo DAC as X/Y, optional Z blanking).
- Fixed vs cathode bias (auto-bias needs fixed bias + a controllable bias supply).
- Multichannel DAC later (one device for L/R/sub) vs the X-Fi + HiFiBerry split.
