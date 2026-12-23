# USB HID Protocol Specification: SLM-441 Sound Level Meter (`64bd:74e3`)

| | |
|---|---|
| Device | SLM-441 handheld digital sound level meter, probably a rebranded Benetech GT1355A. Enumerates as `64bd:74e3 NATIONS N32g45xCustm HID` |
| Vendor software | SoundLab 2.0, installer `SoundLabSetup20250402_03.exe` |
| Document version | 1.6, 2026-12-23 ([changes](#appendix-d-changes)) |
| Basis | Decompiled vendor software, test runs of its protocol library, the user manual, and public notes on the older GM1356 meter, which has the same VID:PID. The decompiled protocol library was recompiled to a bit-identical file, so its logic is known exactly. **All four commands were confirmed on a real SLM-441 under Linux on 2026-12-23.** |

## Contents

1. [Quick start](#1-quick-start)
2. [How sure each fact is](#2-how-sure-each-fact-is)
3. [USB transport](#3-usb-transport)
4. [Message rules](#4-message-rules)
5. [The flags byte](#5-the-flags-byte)
6. [Command `B3`: read current level](#6-command-b3-read-current-level)
7. [Command `56`: write settings](#7-command-56-write-settings)
8. [Commands `B5` and `C4`: download recordings](#8-commands-b5-and-c4-download-recordings)
9. [Timing, retries and error handling](#9-timing-retries-and-error-handling)
10. [What the protocol cannot do](#10-what-the-protocol-cannot-do)
11. [Open questions and how to settle them](#11-open-questions-and-how-to-settle-them)
12. [Test vectors](#12-test-vectors)
13. [Reference implementation (Python)](#13-reference-implementation-python)
14. [Appendix A: vendor application behaviour](#appendix-a-vendor-application-behaviour)
15. [Appendix B: device characteristics](#appendix-b-device-characteristics)
16. [Appendix C: sources](#appendix-c-sources)
17. [Appendix D: changes](#appendix-d-changes)

---

## 1. Quick start

- Open the HID device with VID `0x64BD`, PID `0x74E3`. No initialisation command is needed.
- Every message in both directions is one **8-byte HID report without a report ID**.
- The host always speaks first. The meter answers each command with one report **[I]**: the vendor app is written this way, and no unsolicited reports are known.
- There is no checksum, sequence number or length field.

| Command | Byte 0 | Byte 1 | Bytes 2–7 | Reply |
|---|---|---|---|---|
| Read current level | `B3` | padding | padding | level (2 bytes), flags (1 byte), 5 unknown bytes |
| Write settings | `56` | flags | padding | byte 0 = `C4` |
| Begin recording download | `B5` | padding | padding | byte 0 = `EF` |
| Get next 8 bytes of recordings | `C4` | padding | padding | 8 raw data bytes |

Padding is `23` (ASCII `#`) or `00`; see [section 4.1](#41-padding).

A minimal live reading:

```
host  -> B3 00 00 00 00 00 00 00
meter -> 02 02 40 xx xx xx xx xx      0x0202 = 514 -> 51.4 dB; flags 0x40 = FAST, A-weighted
```

## 2. How sure each fact is

Facts carry a tag where the origin matters.

| Tag | Meaning |
|---|---|
| **[V]** | Taken directly from the vendor's code |
| **[M]** | Stated in the user manual |
| **[P]** | Reported by independent projects for the older GM1356 (same VID:PID, different hardware generation) |
| **[I]** | Inferred. The reasoning is given, but confirm it on your meter |

Untagged protocol facts are **[V]**. Advice on how to write the app ("should", "do not") is a recommendation, not vendor behaviour, unless tagged.

## 3. USB transport

### 3.1 Identification

| Field | Value |
|---|---|
| Vendor ID | `0x64BD` |
| Product ID | `0x74E3` |
| Strings shown by `lsusb` | `NATIONS`, `N32g45xCustm HID` (spelled that way) |
| Class | HID; the operating system's standard HID driver is enough |

The VID:PID pair is shared with the GM1356, the BAFX3608 and possibly other models **[P]**, so it does not identify the exact model. The vendor app opens the first HID interface that matches VID and PID. No model, serial-number or firmware-version query is known.

### 3.2 Reports

| Property | Value | Origin |
|---|---|---|
| Input report (meter to host) | 8 bytes | confirmed on an SLM-441 |
| Output report (host to meter) | 8 bytes | confirmed on an SLM-441 |
| Report IDs | none | confirmed on an SLM-441 |
| Feature reports | not used by the vendor app | [V] |

Why 8 bytes: the vendor app sends its repeated polls from a 9-byte buffer (1 report-ID byte + 8 data bytes) through a library that copies as many bytes as the device's output report needs. A longer report would make that copy fail and stop polling. The app also treats 9 received bytes as a complete message. Independent GM1356 implementations use 8 bytes as well.

Why no report ID: the app always sends `00` in the report-ID position. On Windows that means the device does not use numbered reports.

Commands other than the repeated polls are built as 65-byte buffers in the vendor code. This is only an oversized buffer: the USB library truncates it to the real report length.

### 3.3 Endpoints

Descriptors of a real SLM-441:

| Property | Value |
|---|---|
| Speed | full speed (12 Mbit/s), USB 1.10 |
| Interface | 0, HID, one configuration |
| Interrupt IN | `0x81`, 8 bytes, polling interval 10 ms |
| Interrupt OUT | `0x02`, 8 bytes, polling interval 10 ms |
| Report descriptor | 52 bytes, two usages, vendor-defined usage page `FFA0`, 8 bytes in each direction, no report ID |
| Power | bus powered, 100 mA |
| Serial number | none, so two meters can only be told apart by their USB port |

Two independent GM1356 projects report the same endpoints **[P]**. Other models may still differ, so read the addresses from the descriptors if you use libusb. A HID API such as HIDAPI, hidraw or WebHID handles this for you. HIDAPI may list the meter twice with the same path, once per usage.

The report descriptor of a real SLM-441:

```
06 A0 FF 09 01 A1 01 09 02 A1 00 06 A1 FF 09 03 09 04 15 80 25 7F 35 00 45 FF
75 08 95 08 81 02 09 05 09 06 15 80 25 7F 35 00 45 FF 75 08 95 08 91 02 C0 C0
```

### 3.4 Report-ID byte in each API

All offsets in this document are **payload offsets**: byte 0 is the first real data byte, never a report ID. APIs differ in what they add.

| API | Write | Read |
|---|---|---|
| Windows `WriteFile` / `ReadFile` | 9 bytes: `00` + payload | 9 bytes: `00` + payload |
| HIDAPI (all platforms) | 9 bytes: `00` + payload | 8 bytes, payload only |
| Linux `/dev/hidrawN` | 9 bytes: `00` + payload | 8 bytes, payload only |
| WebHID | `sendReport(0, payload)` with 8 bytes | `event.data`, 8 bytes, payload only |
| macOS IOKit | report ID argument `0`, 8-byte payload | 8 bytes, payload only |
| libusb / Android USB host | 8 bytes, payload only | 8 bytes, payload only |

If every decoded value looks shifted by one byte, check this table first.

### 3.5 Platform notes

**Linux.** Without a udev rule, only root can open the device. Create `/etc/udev/rules.d/60-sound-level-meter.rules`:

```
KERNEL=="hidraw*", ATTRS{idVendor}=="64bd", ATTRS{idProduct}=="74e3", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="64bd", ATTR{idProduct}=="74e3", MODE="0660", TAG+="uaccess"
```

Then run `sudo udevadm control --reload && sudo udevadm trigger` and replug the meter. The first line serves hidraw and WebHID, the second serves libusb.

**Windows.** The vendor app opens the device with exclusive access, so your app and SoundLab cannot use it at the same time.

**macOS.** One GM1356 author reported that the older meter did not register as a HID device on macOS **[P]**. It is not known whether this version is affected.

### 3.6 Connecting

Switch the meter on, then plug it in **[M]**. The meter shows `USB` on its display when connected **[M]**.

Measured on a real SLM-441:

- **Switched off means disconnected.** A meter that is switched off disappears from USB, even if it is still plugged in. Its auto off function does the same during a measurement and can only be disabled on the meter.
- **The first request can be lost.** After the meter connects, the first request may get no reply, and further writes on the same handle then time out after about 5 s. Closing and opening the device again solves this. So reopen the device after the first request without a reply. This gives the first level about 0.5 s after connecting, instead of about 6 s.
- **Settings are lost.** After switching off and on, `slow` was back to `fast`. Set the wanted settings again after every connection.

The app should handle removal at any time: treat a read or write error as a disconnect, close the handle, and look for the VID:PID again.

## 4. Message rules

1. Send one command, then wait for its reply before sending the next. The vendor app's download works in this lockstep. It also stops live polling before a download and blocks its settings dialog until the download ends, so never mix other commands into a download.
2. Pad commands to 8 bytes as shown in [section 4.1](#41-padding).
3. Multi-byte numbers are **big-endian**. Dates and times are BCD. The recording interval is plain binary.
4. Replies mostly have no type marker, so interpret each one according to the command you just sent:

| Waiting for reply to | Accept when |
|---|---|
| `B3` | byte 0 is at most `05` (130.0 dB is `05 14`); the reference code allows up to `0F` |
| `56` | byte 0 = `C4` |
| `B5` | byte 0 = `EF` |
| `C4` | any content; the very first block must start with `FD` or `FF` |

5. Discard queued input before starting a new operation. A late reply could otherwise be taken for the answer to the next command. The vendor app discards the first reply it receives after program start, except during a download, and asks again.

> **`C4` has two unrelated meanings.** Sent by the host, it requests recording data. Received in byte 0 after a `56` command, it acknowledges the settings.

> **Do not send unknown opcodes.** Only `B3`, `56`, `B5` and `C4` are known. Others might erase recordings or change calibration.

### 4.1 Padding

Copy what the vendor app sends:

| Command | Padding used by the vendor app |
|---|---|
| `B3`, live polling | `00` |
| `B3`, sent when the settings dialog opens | `23` |
| `56` | `23` |
| `B5` | `23` |
| `C4`, first request of a download | `23` |
| `C4`, all further requests | `00` |

Since both values are used for `B3` and `C4`, the meter evidently ignores the padding of these two **[I]**.

**If `B3` gets no reply, change the padding.** One GM1356 project treats bytes 1–3 of `B3` as an ID and reports that a restarted program got no answer until it sent different bytes **[P]**. Another GM1356 project found these bytes irrelevant **[P]**, and the current vendor app sends constant bytes, so this meter should not need it: 400 identical requests in a row were all answered by a real SLM-441. As a precaution, the reference code switches between `00` and `23` when it retries.

## 5. The flags byte

The same layout is used in live readings, the settings command and recording headers.

| Bit | Mask | Meaning when 0 | Meaning when 1 |
|---|---|---|---|
| 7 | `80` | Battery normal | Battery low (from meter only; send 0) |
| 6 | `40` | SLOW time weighting | FAST time weighting |
| 5 | `20` | Normal | MAX hold |
| 4 | `10` | A frequency weighting | C frequency weighting |
| 3–0 | `0F` | Measuring range code, see below | |

| Range code | Range |
|---|---|
| 0 | 30–130 dB |
| 1 | 30–80 dB |
| 2 | 50–100 dB |
| 3 | 60–110 dB |
| 4 | 80–130 dB |
| 5–15 | Undefined; never send. If received, show the range as unknown |

Notes on this model:

- A real SLM-441 accepts all five range codes and reports them back, although its manual lists only 30–130 dB(A) and 35–130 dB(C). The display does not change with the range. In one quiet A/fast test, selecting 80–130 still returned 35.0–47.6 dB, comparable to readings before and after at 30–130; it did not clip at 80. The sound varied and the readings were not simultaneous, so this does not establish exact equality or cover the other range codes. Keep 30–130 dB.
- Sources disagree on code 1: the vendor code and one GM1356 project say 30–80 dB, another GM1356 document says 30–60 dB, and one GM1356 manual lists 40–90 dB instead **[P]**. It may depend on the model.
- MAX hold works on a real SLM-441, although its checkbox is hidden in the vendor app. After switching it on, the level fell once within 0.5 s and only rose afterwards. While it is on, the reply contains the held maximum and not the current level, so do not use it for averages.
- After changing either one, read the flags back and show what the meter reports.

## 6. Command `B3`: read current level

### Request

| Offset | Value |
|---|---|
| 0 | `B3` |
| 1–7 | padding |

### Reply

| Offset | Size | Field | Encoding |
|---|---|---|---|
| 0–1 | 2 | Sound level | big-endian signed 16-bit integer, **0.1 dB** units |
| 2 | 1 | Flags | [section 5](#5-the-flags-byte) |
| 3–7 | 5 | Unknown | ignored by the vendor app; do not rely on it |

```
level_dB = int16((byte0 << 8) | byte1) / 10
```

The vendor code treats the value as signed. Within the meter's 30–130 dB range this makes no difference.

- One GM1356 README gives the unit as hundredths of a dB. The vendor code and two other GM1356 projects divide by 10, which also fits the meter's 0.1 dB resolution.
- Bytes 3–7 can hold any value, including `FF`. They look like leftovers of earlier messages: `00` after switching on, `FF` after a download. A real GM1356 capture shows `9B 90 DD C0 FF` there **[P]**. Do not treat an `FF` in a live reply as an end marker.
- The reply contains no known timestamp. The vendor app stamps live readings with the computer's clock; do the same.
- **Under- and over-range:** the vendor app shows UNDER when the level is below the range's lower limit and OVER when it is above the upper limit. There is no flag for this; compare the numbers yourself.
- **Poll rate:** on a real SLM-441, the level changes about every 500 ms in FAST and every 1000 ms in SLOW, although the manual claims 8 measurements per second. Polling more often gives no new information. A reply takes about 16 ms.
- `B3` also works while the meter is recording and does not disturb the recording.

This command is also how you read the current settings; there is no separate query.

## 7. Command `56`: write settings

### Request

| Offset | Value |
|---|---|
| 0 | `56` |
| 1 | Flags, [section 5](#5-the-flags-byte), with bit 7 = 0 |
| 2–7 | padding |

### Reply

| Offset | Value |
|---|---|
| 0 | `C4` = accepted |
| 1–7 | Unknown; ignore |

The vendor library has a check for this `C4`, although the app never calls it. Independent GM1356 notes also report `C4` as the reply **[P]**. No error reply is known.

### Procedure

The command replaces **all** settings at once, so always read, change, write and verify:

1. Send `B3` and take the flags byte.
2. Change only the bits you need and clear bit 7.
3. Send `56` with the new flags and wait for `C4`.
4. Send `B3` again and check that the flags match.

| Goal | Command |
|---|---|
| FAST, A, 30–130 dB | `56 40 23 23 23 23 23 23` |
| SLOW, A, 30–130 dB | `56 00 23 23 23 23 23 23` |
| FAST, C, 30–130 dB | `56 50 23 23 23 23 23 23` |
| SLOW, C, 30–130 dB | `56 10 23 23 23 23 23 23` |

## 8. Commands `B5` and `C4`: download recordings

The meter stores up to 43,000 samples **[M]**. A download returns the entire memory as one continuous byte stream, cut into 8-byte pieces.

### 8.1 Sequence

```mermaid
sequenceDiagram
    participant H as Host
    participant M as Meter
    H->>M: B5 (begin)
    M-->>H: EF ... (ready)
    loop until end marker FF
        H->>M: C4 (next block)
        M-->>H: 8 stream bytes
    end
```

1. Discard queued input.
2. Send `B5`. If the reply does not start with `EF`, or none arrives, send `B5` again, up to 10 times.
3. Send `C4`. Append all 8 reply bytes to a buffer. **Every byte is stream data**; there is no block header.
4. Repeat step 3 until the end marker is found.

`C4` carries no address: it always means "next". The app sends `B5` before every import, so `B5` evidently rewinds to the start **[I]**. To restart a failed download, begin again at step 1.

### 8.2 Stream format

```
stream  := session* END
session := HEADER sample_pair*
END     := FF
```

Records are **not aligned** to the 8-byte blocks. Headers and sample pairs routinely span two reports, so concatenate first and parse second, or use an incremental parser.

The first byte at each record boundary gives the record type:

| First byte | Record | Length |
|---|---|---|
| `FD` | Session header | 9 bytes |
| `FF` | End of stream; ignore the rest of the report | 1 byte |
| anything else | Sample pair | 3 bytes |

A sample pair for a level up to 130 dB starts with a byte no higher than `A2`, so it cannot be confused with `FD` or `FF`.

If the memory is empty, the first block starts with `FF`. A real SLM-441 also answers like this while a recording is still running; the data is available after the recording has been stopped.

### 8.3 Session header (9 bytes)

| Offset | Field | Encoding |
|---|---|---|
| 0 | Marker | `FD` |
| 1 | Flags during recording | [section 5](#5-the-flags-byte) |
| 2 | Second | BCD |
| 3 | Minute | BCD |
| 4 | Hour (24 h) | BCD |
| 5 | Day | BCD |
| 6 | Month | BCD |
| 7 | Year | BCD, add 2000 |
| 8 | Sampling interval in seconds | **plain binary**; the meter's menu allows 1–99 **[M]** |

- BCD decoding: `value = (b >> 4) * 10 + (b & 0x0F)`. Example: `53` is 53.
- The time is the start of the recording, from the meter's own clock, with no time zone.
- The vendor app uses only the weighting bit of the flags when it imports. The other bits follow the same layout according to its protocol library, but they are not shown.
- There is no sample count. A session ends where the next `FD` or the final `FF` begins.
- If the date is invalid, for example because the clock was never set, keep the samples and show the time as unknown.

### 8.4 Sample pair (3 bytes = 2 samples)

Two 12-bit big-endian values in units of **0.05 dB**. Live readings use 0.1 dB, so do not share the scaling code.

```
byte 0     byte 1     byte 2
AAAAAAAA   AAAABBBB   BBBBBBBB

raw_A = (byte0 << 4) | (byte1 >> 4)
raw_B = ((byte1 & 0x0F) << 8) | byte2
dB    = raw / 20
```

A is the earlier sample. The time of sample *i*, counted from 0 within its session, is:

```
time(i) = start + i * interval
```

**Odd number of samples.** The format always stores two samples together, and the vendor app always outputs both. How the meter fills the unused half is unknown. Discard a value of `FFF` (204.75 dB) as filler, and treat any other value above about 140 dB as a sign that the stream is out of step.

### 8.5 Detecting the end

Use the record structure: the stream is finished when a **record starts with `FF`**.

The vendor app uses a cruder test and stops as soon as any of the 8 bytes in a block is `FF`. This works as long as recorded levels are multiples of 0.1 dB, because their raw values are then even and the low byte is never `FF`. It would stop early on a value such as 63.95 dB (`4FF`). The structural test has no such weakness. As a fallback, if the meter goes silent and the last block contained an `FF`, treat the download as complete.

If the meter stops answering before the end, see [section 9](#9-timing-retries-and-error-handling).

### 8.6 Worked example

One session with four samples. The session starts 2023-11-30 08:53:28 with a 1 s interval:

```
B5 23 23 23 23 23 23 23  ->  EF xx xx xx xx xx xx xx
C4 23 23 23 23 23 23 23  ->  FD 40 28 53 08 30 11 23
C4 00 00 00 00 00 00 00  ->  01 45 63 2E 3F C6 04 FF
```

| Bytes | Meaning |
|---|---|
| `FD` | Session header |
| `40` | FAST, A, range 30–130 dB, battery normal |
| `28 53 08` | 08:53:28 |
| `30 11 23` | 2023-11-30 |
| `01` | Interval 1 s |
| `45 63 2E` | `456` = 1110 → 55.5 dB; `32E` = 814 → 40.7 dB |
| `3F C6 04` | `3FC` = 1020 → 51.0 dB; `604` = 1540 → 77.0 dB |
| `FF` | End |

| Time | Level |
|---|---|
| 08:53:28 | 55.5 dB(A) |
| 08:53:29 | 40.7 dB(A) |
| 08:53:30 | 51.0 dB(A) |
| 08:53:31 | 77.0 dB(A) |

### 8.7 Download size

A full memory of 43,000 samples is about 64,500 bytes, or roughly 8,064 `C4` round trips. A real SLM-441 needs about 23 ms per block, so about 3 minutes. The total is not announced in advance, so show received bytes or samples and not a percentage. Run the download outside the UI thread.

## 9. Timing, retries and error handling

### Vendor timing

| Situation | Vendor behaviour |
|---|---|
| Live poll period | interval × 1000 − 5 ms |
| No data during a download | Sends `C4` again 400–800 ms after the last reply, then every 400 ms |
| Still no data | Gives up after the fifth repeat and uses what it has received |
| Wrong reply to `B5` | Repeats `B5`, up to 10 times |
| No reply at all to `B5` | Does not repeat `B5`. The same timer sends `C4` five times, then the import ends without a result |

### Recommended handling

| Event | Action |
|---|---|
| No reply to `B3`, `56` or `B5` within 400 ms | Send again, up to 5 times (10 for `B5`), then report the device as not responding |
| Still no reply to `B3` | Change the padding, [section 4.1](#41-padding) |
| Unexpected reply | Ignore it and keep waiting until the timeout |
| No reply to `C4` within 400 ms | Send `C4` again. If the reply was only late, both replies should arrive in order and the stream stays correct **[I]** |
| Download gives up without an `FF` in the last block, or a sample is implausible | Discard the result and restart from `B5` |
| Read or write error | Treat as disconnected |

**Why integrity needs care.** A lost block cannot be detected directly. Repeating `C4` probably fetches the *following* block **[I]**, so 8 bytes would be missing. What happens next depends on how many blocks are lost:

- **One or two blocks:** 8 or 16 is not a multiple of 3, so everything after the gap is misaligned. In simulations with one lost block, an impossible level (above 140 dB) gave this away in 66% of downloads with 10 samples per session and in 99% with 1,000. Short recordings can therefore be wrong without an obvious sign.
- **Three blocks in a row:** 24 bytes are exactly 8 sample pairs, so the alignment survives. Unless a header is hit, 16 samples are simply missing and all later times in that session are wrong.

Useful checks, strongest first:

1. Download twice and compare.
2. Compare the number of samples with the record shown on the meter.
3. Be suspicious of odd raw values. With 0.1 dB steps every raw value should be even **[I]**; this was true for all 66 samples of a recording from a real SLM-441.

## 10. What the protocol cannot do

The vendor app contains no command for any of these. Use the meter's own menu:

- Setting the meter's date and time
- Starting or stopping a recording, or setting its interval and amount
- Deleting recordings
- Alarm light on/off and the red and yellow thresholds
- Automatic switch-off, display language, factory reset, display hold
- Reading model, serial number, firmware version or exact battery level

The low and high alarm values in SoundLab are used only by the PC application and are never sent to the meter.

## 11. Open questions and how to settle them

| # | Question | How to check |
|---|---|---|
| 1 | Whether range codes change accuracy or readings in other conditions. Code 4 still returns values below 80 dB, comparable to code 0; the display stays the same | Compare controlled, stable levels across all codes and near their limits |
| 2 | Filling of an odd-numbered last sample. All recordings seen so far had an even count | Record an odd number of samples and look at the last 3-byte record |
| 3 | Bytes 1–7 of the `C4` and `EF` acknowledgements, for example `C4 F6 40 FF FF FF FF FF` and `EF 7E 40 00 00 00 00 00`. They look like leftovers | Compare many of them |

None of these prevents a working implementation of sections 6 to 8.

## 12. Test vectors

These were checked by running the vendor's own protocol library and a copy of its import routine. Use them as unit tests.

### Live replies (`xx` = any value)

| Payload | Level | Flags decoded |
|---|---|---|
| `02 02 40 xx xx xx xx xx` | 51.4 dB | FAST, A, range 0 |
| `03 AC 10 xx xx xx xx xx` | 94.0 dB | SLOW, C, range 0 |
| `05 14 E4 xx xx xx xx xx` | 130.0 dB | Battery low, FAST, MAX, A, range 4 |
| `02 92 74 9B 90 DD C0 FF` | 65.8 dB | FAST, MAX, C, range 4. Captured from a real GM1356 **[P]** |

### Settings

| Settings | Payload |
|---|---|
| FAST, A, range 0 | `56 40 23 23 23 23 23 23` |
| SLOW, C, range 4 | `56 14 23 23 23 23 23 23` |
| FAST, MAX, A, range 0 | `56 60 23 23 23 23 23 23` |

### Download with two sessions and unaligned records

```
FD 40 00 00 12 01 06 25
05 4B 04 BA FD 10 30 15
12 01 06 25 0A 75 87 54
FF FF FF FF FF FF FF FF
```

| Session | Time | Level |
|---|---|---|
| 1 (FAST, 5 s) | 2025-06-01 12:00:00 | 60.00 dB(A) |
| 1 | 2025-06-01 12:00:05 | 60.50 dB(A) |
| 2 (SLOW, 10 s) | 2025-06-01 12:15:30 | 94.00 dB(C) |
| 2 | 2025-06-01 12:15:40 | 93.80 dB(C) |

### Empty memory

`FF FF FF FF FF FF FF FF` → no sessions.

## 13. Reference implementation (Python)

The Rust implementation of this repository is in `crates/slm-protocol` and `crates/slm-device`.

This is a complete client for live readings, settings and downloads. The encoding and decoding functions do no I/O and can be ported directly.

```
pip install hidapi
python slm.py live                          # one reading per second, with raw bytes
python slm.py set --speed fast --weighting A
python slm.py dump recordings.csv
```

The decoding matched the vendor's code on 597 generated cases, including 300 downloads with 317,496 samples in total. The request logic was tested only against a simulated meter, including lost and late replies.

```python
#!/usr/bin/env python3
"""Reference client for the 64bd:74e3 USB sound level meter.  Needs: pip install hidapi"""
import argparse, csv, sys, time
from collections import namedtuple
from datetime import datetime, timedelta

VID, PID = 0x64BD, 0x74E3
REPORT_LEN = 8
CMD_MEASURE, CMD_SETTINGS, CMD_HIST_BEGIN, CMD_HIST_NEXT = 0xB3, 0x56, 0xB5, 0xC4
ACK_SETTINGS, ACK_HIST_BEGIN = 0xC4, 0xEF
HIST_HEADER, HIST_END = 0xFD, 0xFF
RANGES = {0: (30, 130), 1: (30, 80), 2: (50, 100), 3: (60, 110), 4: (80, 130)}


class ProtocolError(Exception):
    pass


# ---------- pure encoding / decoding (no I/O) ----------
Status = namedtuple("Status", "low_battery fast max_hold weighting range")
Reading = namedtuple("Reading", "db status raw")


def command(opcode, *args, pad=0x23):
    """8-byte payload: opcode, arguments, padding.  The vendor app pads repeated polls with 0."""
    return bytes([opcode, *args]).ljust(REPORT_LEN, bytes([pad]))


def decode_flags(b):
    return Status(bool(b & 0x80), bool(b & 0x40), bool(b & 0x20),
                  "C" if b & 0x10 else "A", b & 0x0F)


def encode_flags(s):
    if s.range not in RANGES:
        raise ValueError("range must be 0..4")
    return ((0x40 if s.fast else 0) | (0x20 if s.max_hold else 0)
            | (0x10 if s.weighting == "C" else 0) | s.range)


def decode_reading(p):
    return Reading(int.from_bytes(p[0:2], "big", signed=True) / 10, decode_flags(p[2]), bytes(p))


def bcd(b):
    return (b >> 4) * 10 + (b & 0x0F)


class Session:
    def __init__(self, header):
        self.status = decode_flags(header[1])
        sec, minute, hour, day, month, year = (bcd(b) for b in header[2:8])
        try:
            self.start = datetime(2000 + year, month, day, hour, minute, sec)
        except ValueError:
            self.start = None            # meter clock was not set
        self.interval = header[8]        # seconds, plain binary
        self.samples = []                # dB

    def rows(self):
        for i, db in enumerate(self.samples):
            t = self.start and self.start + timedelta(seconds=i * self.interval)
            yield t, db, self.status.weighting


class HistoryParser:
    """Incremental parser for the concatenated 8-byte history payloads."""

    def __init__(self):
        self.buf, self.sessions, self.done = bytearray(), [], False

    def feed(self, payload):
        self.buf += payload
        while self.buf and not self.done:
            lead = self.buf[0]
            if lead == HIST_END:
                self.done = True
            elif lead == HIST_HEADER:
                if len(self.buf) < 9:
                    return
                self.sessions.append(Session(self.buf[:9]))
                del self.buf[:9]
            else:
                if len(self.buf) < 3:
                    return
                if not self.sessions:
                    raise ProtocolError("history does not start with 0xFD")
                b0, b1, b2 = self.buf[:3]
                del self.buf[:3]
                for raw in (b0 << 4 | b1 >> 4, (b1 & 0x0F) << 8 | b2):
                    if raw == 0xFFF:     # filler, not a sample
                        continue
                    if raw > 2800:       # > 140 dB: stream has lost alignment
                        raise ProtocolError("history stream out of sync")
                    self.sessions[-1].samples.append(raw / 20)


# ---------- transport ----------
class HidTransport:
    def __init__(self):
        import hid
        self.dev = hid.device()
        self.dev.open(VID, PID)

    def write(self, payload):
        if self.dev.write(b"\x00" + payload) < 0:   # 0x00 = "no report ID"
            raise OSError("HID write failed")

    def read(self, timeout_ms):
        """Return one 8-byte payload, or None on timeout."""
        r = self.dev.read(REPORT_LEN, max(1, int(timeout_ms)))
        return bytes(r) if r else None


# ---------- operations ----------
class Meter:
    def __init__(self, transport, timeout_ms=400, tries=5):
        self.t, self.timeout, self.tries = transport, timeout_ms, tries

    def _drain(self):
        for _ in range(64):              # bounded, in case the device never stops sending
            if not self.t.read(1):
                break

    def _transact(self, cmd, accept, tries=None, alt=None):
        for n in range(tries or self.tries):
            self.t.write(alt if alt and n % 2 else cmd)
            end = time.monotonic() + self.timeout / 1000
            while (left := end - time.monotonic()) > 0:
                p = self.t.read(left * 1000)
                if p is None:
                    break
                if len(p) == REPORT_LEN and accept(p):
                    return p
        raise TimeoutError(f"no valid reply to 0x{cmd[0]:02X}")

    def measure(self):
        self._drain()
        # no type byte in this reply; first byte is the level's high byte (<= 0x05)
        # retries alternate the padding: some GM1356 units ignored a repeated B3 (spec 4.1)
        return decode_reading(self._transact(command(CMD_MEASURE, pad=0), lambda p: p[0] < 0x10,
                                             alt=command(CMD_MEASURE)))

    def configure(self, **changes):
        """configure(fast=True, weighting='C', max_hold=False, range=0)"""
        wanted = self.measure().status._replace(**changes)
        self._transact(command(CMD_SETTINGS, encode_flags(wanted)),
                       lambda p: p[0] == ACK_SETTINGS)
        return self.measure().status

    def history(self, progress=None):
        self._drain()
        self._transact(command(CMD_HIST_BEGIN), lambda p: p[0] == ACK_HIST_BEGIN, tries=10)
        parser, received, last = HistoryParser(), 0, b""
        while not parser.done:
            # before the first block, skip stray replies: it must start with FD or FF
            ok = ((lambda p: True) if received else
                  (lambda p: p[0] in (HIST_HEADER, HIST_END)))
            try:
                last = self._transact(command(CMD_HIST_NEXT, pad=0 if received else 0x23), ok)
            except TimeoutError:
                if HIST_END in last:     # vendor's looser end rule
                    break
                raise
            parser.feed(last)
            received += REPORT_LEN
            if progress:
                progress(received)
        self._drain()
        return parser.sessions


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="op", required=True)
    live = sub.add_parser("live")
    live.add_argument("-i", "--interval", type=float, default=1.0)
    cfg = sub.add_parser("set")
    cfg.add_argument("--speed", choices=["fast", "slow"])
    cfg.add_argument("--weighting", choices=["A", "C"])
    cfg.add_argument("--range", type=int, choices=range(5))
    cfg.add_argument("--max", choices=["on", "off"])
    dump = sub.add_parser("dump")
    dump.add_argument("file")
    a = ap.parse_args()
    m = Meter(HidTransport())
    if a.op == "live":
        while True:
            r = m.measure()
            print(datetime.now().isoformat(timespec="seconds"), f"{r.db:5.1f} dB{r.status.weighting}",
                  "FAST" if r.status.fast else "SLOW", "MAX" if r.status.max_hold else "",
                  "LOWBATT" if r.status.low_battery else "", r.raw.hex(" "), flush=True)
            time.sleep(a.interval)
    elif a.op == "set":
        ch = {}
        if a.speed: ch["fast"] = a.speed == "fast"
        if a.weighting: ch["weighting"] = a.weighting
        if a.range is not None: ch["range"] = a.range
        if a.max: ch["max_hold"] = a.max == "on"
        print(m.configure(**ch))
    else:
        sessions = m.history(lambda n: print(f"\r{n} bytes", end="", file=sys.stderr))
        with open(a.file, "w", newline="") as f:
            w = csv.writer(f)
            w.writerow(["session", "time", "dB", "weighting"])
            for n, s in enumerate(sessions, 1):
                for t, db, wt in s.rows():
                    w.writerow([n, t or "", f"{db:.2f}", wt])
        print(f"\n{len(sessions)} sessions, {sum(len(s.samples) for s in sessions)} samples")


if __name__ == "__main__":
    main()
```

## Appendix A: vendor application behaviour

This is useful when comparing USB captures. These are quirks, not requirements.

- Padding differs by situation; see [section 4.1](#41-padding).
- The settings dialog sends a `B3` when it opens (twice if this is the first reply since program start) and one `56` when OK is pressed. It does not check the acknowledgement.
- During an import, the 400 ms timer already runs while the app waits for `EF`. If the meter needs more than about 800 ms to answer `B5`, the app sends a `C4` too early. Do not copy this.
- The parser does not expect a session without samples (`FD` header directly followed by another `FD`). The reference parser handles it.
- Live values below the low alarm (default 30 dB) or above the high alarm (default 45 dB) are highlighted by the app only, and can trigger a sound on the PC. Imported values are highlighted in the same way.

## Appendix B: device characteristics

From the user manual, useful for validation and user interface limits.

| Property | Value |
|---|---|
| Measuring range | 30–130 dB(A), 35–130 dB(C) |
| Accuracy | ±1.5 dB at 94 dB, 1 kHz |
| Resolution | 0.1 dB |
| Frequency response | 31.5 Hz – 8.5 kHz |
| Measuring rate | FAST 8 per second, SLOW 1 per second |
| Storage | 43,000 samples |
| Recording interval | 1–99 s, set on the meter |
| Samples per recording | adjustable from 10 to 99,999; recording stops at the set amount or at 43,000 samples |
| Calibration | 94 dB at 1 kHz, using the screw on the device; not available over USB |

## Appendix C: sources

| Source | Used for |
|---|---|
| `SoundLevelProtocol.dll` (with its XML documentation) | Commands, flags, live reply, session header |
| `SoundLevel.exe` | Sequences, timing, sample encoding, end detection |
| `UsbLibrary.dll` | Report handling |
| User manual `441_E.pdf` | Device characteristics and menu functions |
| [pvachon/gm1356](https://github.com/pvachon/gm1356) | Cross-check: 8-byte reports, flags, ranges, `C4` acknowledgement (GM1356) |
| [dobra-noc/gm1356, PROTOCOL.md](https://github.com/dobra-noc/gm1356/blob/master/PROTOCOL.md) | Cross-check: 8-byte interrupt transfers, endpoints, level unit, captured reply, `B3` ID behaviour (GM1356) |
| [classilla GM1356 gist](https://gist.github.com/classilla/4b8780e853e4d93eba8fa5ef789d9c47) | Cross-check: 8-byte transfers, big-endian 0.1 dB, endpoints, macOS remark (GM1356) |

## Appendix D: changes

**1.6** Range code 4 (80–130 dB) still returns levels below 80 dB.

**1.5** The range does not change the display. Time to the first reading after connecting.

**1.4** Measurements from a real SLM-441: reply time, update rate, ranges, MAX hold, behaviour after switching on and off, readings during a recording, report descriptor. Corrected the update rate, which the manual gives too high.

**1.3** Live readings, changing weighting and response, downloading a recording, report length, missing report IDs and endpoints confirmed on a real SLM-441. Added its descriptors and its behaviour during a recording.

**1.2** Added the product name SLM-441, the BAFX3608 and another reading of range code 1.

**1.1** (review against the decompiled source, the manual and one further GM1356 source)

- Corrected the padding advice: repeated `B3` and `C4` requests now use `00`, exactly like the vendor app. Added section 4.1 and the advice for a meter that ignores a repeated `B3`.
- Corrected the claim about lost blocks: they are not always noticeable, and three in a row leave no trace. Added simulated figures and checks.
- Corrected the live level to a signed integer.
- Corrected the description of what happens when `B5` gets no answer, and of the reply the vendor app discards.
- Marked several statements as inferred that had been given as fact.
- Added a captured GM1356 reply as a test vector and a warning about `FF` in live replies.
- Reference code: vendor padding, alternate padding on retry, signed level, limited clearing of old input.

**1.0** First version.
