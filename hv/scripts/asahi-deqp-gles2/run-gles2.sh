#!/bin/sh
# The runner of asahi GZ8b in the guest (hv/scripts/asahi-deqp-gles2.sh puts
# it at the root of the image): runs deqp-gles2 on the case files of the
# image named by number (`run-gles2.sh 0 1 2` for 000.txt to 002.txt, every
# file with no argument) and prints, for each file, one line for each case
# that did not pass and one line of counts:
#
#   @R <status> <case> <message>
#   @C <file> <cases> Pass=<n> Fail=<n> ...
#
# A case that ends deqp-gles2 (a crash, an abort) is `Crash` with the exit
# status, and deqp-gles2 is started again on the cases after it. When a
# start reaches no case, the cases left are `NotRun` and the file ends.
# The surface is the one of Mesa's own runs of the suite: a pbuffer of 256
# by 256 in the configuration rgba8888d24s8ms0 (EGL's first configuration
# is RGB565, and the invariance group needs 256 by 256). BusyBox sh and
# awk: the initramfs of the stage gz22 has nothing else.
# check-shell-paths: no-errexit deqp-gles2 fails by design: its status is a result
img=${GZ8B_IMAGE:-/mnt}
# The kernel's messages stay off the console: the GPU driver prints a dozen
# lines for each channel error, and the serial port carries the results.
dmesg -n 1 2>/dev/null
cd "$img/deqp-gles2" || exit 1
export LD_LIBRARY_PATH=$img/deqp-gles2/lib:/lib:/usr/lib
export EGL_PLATFORM=surfaceless MESA_SHADER_CACHE_DISABLE=true HOME=/tmp
if [ $# -eq 0 ]; then
	set -- $(ls "$img/caselists" | sed -n 's/^0*\([0-9][0-9]*\)\.txt$/\1/p')
fi
for n in "$@"; do
	file=$(printf '%s/caselists/%03d.txt' "$img" "$n")
	[ -s "$file" ] || { echo "@E no case file $file"; continue; }
	cp "$file" /tmp/gz8b-left.txt
	: >/tmp/gz8b-results.txt
	while [ -s /tmp/gz8b-left.txt ]; do
		./deqp-gles2 --deqp-caselist-file=/tmp/gz8b-left.txt \
			--deqp-gl-config-name=rgba8888d24s8ms0 \
			--deqp-surface-type=pbuffer --deqp-surface-width=256 \
			--deqp-surface-height=256 --deqp-log-filename=/tmp/gz8b.qpa \
			--deqp-log-images=disable --deqp-log-shader-sources=disable \
			--deqp-watchdog=disable >/tmp/gz8b.out 2>&1
		status=$?
		# One line a case: <status> <case> <message>. A case with no
		# status line is the one that ended the program.
		awk -v status="$status" '
			/^Test case '\''/ {
				if (name != "") print "Crash", name, "exit " status
				name = $0; sub(/^Test case '\''/, "", name); sub(/'\''\.\.$/, "", name)
				next
			}
			name != "" && /^  [A-Za-z]+ \(.*\)$/ {
				line = $0; sub(/^  /, "", line)
				kind = line; sub(/ .*/, "", kind)
				msg = line; sub(/^[A-Za-z]+ \(/, "", msg); sub(/\)$/, "", msg)
				print kind, name, msg
				name = ""
			}
			END { if (name != "") print "Crash", name, "exit " status }
		' /tmp/gz8b.out >/tmp/gz8b-run.txt
		if [ ! -s /tmp/gz8b-run.txt ]; then
			echo "@E deqp-gles2 reached no case (exit $status):"
			tail -n 20 /tmp/gz8b.out
			awk '{ print "NotRun", $0, "deqp-gles2 reached no case" }' /tmp/gz8b-left.txt >>/tmp/gz8b-results.txt
			break
		fi
		cat /tmp/gz8b-run.txt >>/tmp/gz8b-results.txt
		# The cases that have no line yet, in the order of the file.
		awk 'NR == FNR { done[$2] = 1; next } !($0 in done)' \
			/tmp/gz8b-run.txt /tmp/gz8b-left.txt >/tmp/gz8b-next.txt
		mv /tmp/gz8b-next.txt /tmp/gz8b-left.txt
	done
	awk '$1 != "Pass" { print "@R", $0 }' /tmp/gz8b-results.txt
	awk -v file="$(basename "$file" .txt)" '
		{ count[$1]++; total++ }
		END {
			line = "@C " file " " total
			for (kind in count) line = line " " kind "=" count[kind]
			print line
		}
	' /tmp/gz8b-results.txt
done
echo "@D gz8b done"
