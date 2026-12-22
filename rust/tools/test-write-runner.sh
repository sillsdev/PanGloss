#!/bin/bash
# cargo target runner: appends "<bytes this test process and its children sent to disk>\t<binary> <args>" to $PANGLOSS_TEST_WRITE_LOG
"$@"
status=$?
written=0
while read -r key value; do
  [ "$key" = write_bytes: ] && written=$value
done < "/proc/$$/io"
binary=${1##*/}
shift
printf '%s\t%s %s\n' "$written" "$binary" "$*" >> "$PANGLOSS_TEST_WRITE_LOG"
exit "$status"
