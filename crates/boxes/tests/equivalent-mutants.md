# Equivalent mutants

cargo-mutants' mutants of sb-boxes that change nothing sb-boxes can show
(`scripts/check.sh full`'s mutation step, judged by sb-boxes' and
sb-motd's tests): each mutant's name, then why. They stay missed in the
score; this list is not counted as caught.

- `crates/boxes/src/discovery.rs:50:32: replace | with & in open_regular`: the path is checked to be a regular file before the open, and O_NONBLOCK and O_NOCTTY change nothing for one.
- `crates/boxes/src/discovery.rs:50:32: replace | with ^ in open_regular`: the path is checked to be a regular file before the open, and O_NONBLOCK and O_NOCTTY change nothing for one.
- `crates/boxes/src/discovery.rs:50:51: replace | with & in open_regular`: the path is checked to be a regular file before the open, and O_NONBLOCK and O_NOCTTY change nothing for one.
- `crates/boxes/src/discovery.rs:50:51: replace | with ^ in open_regular`: the path is checked to be a regular file before the open, and O_NONBLOCK and O_NOCTTY change nothing for one.
- `crates/boxes/src/discovery.rs:50:68: replace | with ^ in open_regular`: the flags are distinct bits, so ^ equals |.
- `crates/boxes/src/generate.rs:205:16: replace > with >= in adjust_size`: the height and width drawn take the text's size anyway (draw's target_w and target_h), which is what grow adds at a padding of 0.
- `crates/boxes/src/input.rs:53:38: replace == with != in read_lines`: only the vector's starting capacity changes.
- `crates/boxes/src/input.rs:76:28: replace > with >= in read_lines`: an empty line read as BxStr::new of no characters equals BxStr::empty().
- `crates/boxes/src/input.rs:114:49: replace > with >= in analyze`: cut_front(0) returns the line unchanged and saturating_sub(0) the same width.
- `crates/boxes/src/rules.rs:238:22: replace || with && in Writer<'_, '_>::emit`: the result past MAX_RESULT still fails as TooLarge at replace's next length check.
- `crates/boxes/src/rules.rs:296:72: replace + with * in Writer<'_, '_>::write`: a write range never ends between a backslash and an E, and get() past the replacement reads None.
- `crates/boxes/src/rules.rs:296:72: replace + with - in Writer<'_, '_>::write`: a write range never ends between a backslash and an E, and get() past the replacement reads None.
- `crates/boxes/src/rules.rs:296:76: replace < with <= in Writer<'_, '_>::write`: a write range never ends between a backslash and an E, and get() past the replacement reads None.
- `crates/boxes/src/rules.rs:318:56: replace < with <= in Writer<'_, '_>::dollar`: the index past a range is a conditional's ':' or '}', or the replacement's end, and both versions give the same error there.
- `crates/boxes/src/rules.rs:354:50: replace || with && in Writer<'_, '_>::dollar`: text_end counts every ${ the writer parses, so its closing brace lies inside the range.
- `crates/boxes/src/rules.rs:373:53: replace + with * in Writer<'_, '_>::dollar`: the scan for the second text starts at or just before the ':' that ended the first, which holds no ${, backslash or brace, and ends at the same '}'.
- `crates/boxes/src/rules.rs:373:53: replace + with - in Writer<'_, '_>::dollar`: the scan for the second text starts at or just before the ':' that ended the first, which holds no ${, backslash or brace, and ends at the same '}'.
- `crates/boxes/src/rules.rs:384:46: replace || with && in Writer<'_, '_>::dollar`: the index past a range is a conditional's ':' or '}', never '>'.
- `crates/boxes/src/rules.rs:428:42: replace - with + in Writer<'_, '_>::reference`: a group past the last fails as unknown in group() just after.
- `crates/boxes/src/rules.rs:428:42: replace - with / in Writer<'_, '_>::reference`: a group past the last fails as unknown in group() just after.
- `crates/boxes/src/rules.rs:435:22: replace > with < in Writer<'_, '_>::reference`: a group past the last fails as unknown in group() just after, with the same message.
- `crates/boxes/src/rules.rs:435:22: replace > with == in Writer<'_, '_>::reference`: a group past the last fails as unknown in group() just after, with the same message.
- `crates/boxes/src/rules.rs:435:22: replace > with >= in Writer<'_, '_>::reference`: a group past the last fails as unknown in group() just after, with the same message.
- `crates/boxes/src/rules.rs:435:26: replace + with * in Writer<'_, '_>::reference`: a group past the last fails as unknown in group() just after, with the same message.
- `crates/boxes/src/rules.rs:435:26: replace + with - in Writer<'_, '_>::reference`: a group past the last fails as unknown in group() just after, with the same message.
- `crates/boxes/src/rules.rs:458:23: replace += with *= in Writer<'_, '_>::text_end`: after \E the loop's step lands on the E or the backslash again, which ends literal mode the same way.
- `crates/boxes/src/rules.rs:458:23: replace += with -= in Writer<'_, '_>::text_end`: after \E the loop's step lands on the E or the backslash again, which ends literal mode the same way.
- `crates/boxes/src/rules.rs:470:23: replace += with *= in Writer<'_, '_>::text_end`: after ${ the loop's step passes the {, which is no special character.
- `crates/boxes/src/rules.rs:488:25: replace + with * in Writer<'_, '_>::escape`: a backslash is never the last character of a range but the replacement's own end, where get() reads None.
- `crates/boxes/src/rules.rs:488:29: replace < with <= in Writer<'_, '_>::escape`: a backslash is never the last character of a range but the replacement's own end, where get() reads None.
- `crates/boxes/src/rules.rs:533:53: replace < with <= in Writer<'_, '_>::check_escape`: a backslash is never the last character of a range but the replacement's own end, where get() reads None.
- `crates/boxes/src/rules.rs:658:5: replace whole_only -> bool with false`: whole_only only chooses find over captures: a false answer gives the same result, and these mutants only make it false more often.
- `crates/boxes/src/rules.rs:661:32: replace match guard d.is_ascii_digit() with false in whole_only`: whole_only only chooses find over captures: a false answer gives the same result, and these mutants only make it false more often.
- `crates/boxes/src/rules.rs:666:24: replace + with * in whole_only`: whole_only only chooses find over captures: a false answer gives the same result, and these mutants only make it false more often.
- `crates/boxes/src/rules.rs:668:13: delete match arm ('$', Some('$' | '&' | '`' | '\'' | '_')) in whole_only`: whole_only only chooses find over captures: a false answer gives the same result, and these mutants only make it false more often.
- `crates/boxes/src/rules.rs:670:33: replace match guard e.is_ascii_digit() || e == 'g' with true in whole_only`: whole_only only chooses find over captures: a false answer gives the same result, and these mutants only make it false more often.
- `crates/boxes/src/rules.rs:671:13: delete match arm ('\\', Some(_)) in whole_only`: whole_only only chooses find over captures: a false answer gives the same result, and these mutants only make it false more often.
- `crates/boxes/src/text.rs:137:5: replace is_keycap_base -> bool with false`: a keycap's width is its base's, and the base's width plus 0 for VS16 and U+20E3 is the same.
- `crates/boxes/src/text.rs:177:5: replace keycap_sequence_length -> usize with 0`: a keycap's width is its base's, and the base's width plus 0 for VS16 and U+20E3 is the same.
- `crates/boxes/src/text.rs:222:50: replace && with || in width_with_emoji`: a keycap base taking the sequence rules without U+FE0F or U+20E3 after it gets its own width and no rest, and an ASCII character that isn't a base gets the same from them before either, since no ASCII character is a valid VS16 base but the keycaps' bases.
- `crates/boxes/src/text.rs:369:13: delete field ascii from struct Self expression in BxStr::analyse`: the field then starts as an empty String, and only its starting capacity changes.
- `crates/boxes/src/text.rs:442:9: replace BxStr::empty -> Self with Default::default()`: BxStr::spaces(0) equals the derived default.
