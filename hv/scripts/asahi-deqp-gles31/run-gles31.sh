#!/bin/sh
# The runner of asahi GZ15b in the guest (hv/scripts/asahi-deqp-gles31.sh
# puts it at the root of the image): runs deqp-gles31 on the cases of the
# must-pass list that each argument names and prints one line for each
# case that did not pass and one line of counts for each argument:
#
#   @R <status> <case> <message>
#   @C <argument> <cases> Pass=<n> Fail=<n> ...
#   @Q <case> <message>
#
# An `@Q` line is one of the first eight messages of dEQP's log of a case
# that name an error or what was expected (card GZ18c): the values a
# comparison found wrong, which the status line does not give.
# An argument that ends in `.` is a prefix and names every case under it
# (`dEQP-GLES31.functional.compute.`); another argument is one case name.
# A case that ends deqp-gles31 (a crash, an abort) is `Crash` with the
# exit status, and deqp-gles31 is started again on the cases after it.
# When a start reaches no case, the cases left are `NotRun`. An argument
# that names no case prints `@E`. `--list <argument>...` prints the names
# and runs nothing. BusyBox sh and awk: the initramfs has nothing else.
# The same runner serves the image of deqp-gles3 (card GZ18b): it runs the
# module whose folder the image holds. GZ15B_CONFIG names the EGL config of
# the pbuffer (`--deqp-gl-config-name`, card GZ19: `rgba8888d24s8ms0`, the
# config of the must-pass lists); else dEQP takes its default.
# GZ15B_SIZE is the width and height of the pbuffer (else 64; the
# must-pass lists of GLES 3.1 run at 256, and geometry_shading needs it).
# check-shell-paths: no-errexit a case that fails or crashes deqp-gles31 is a result, and the runner goes on
img=${GZ15B_IMAGE:-/mnt}
if [ -d "$img/deqp-gles31" ]; then m=gles31; else m=gles3; fi
list=$img/caselists/$m-main.txt
names() {
	case "$1" in
	*.) awk -v p="$1" 'index($0, p) == 1' "$list" ;;
	*) awk -v c="$1" '$0 == c' "$list" ;;
	esac
}
if [ "${1:-}" = "--list" ]; then
	shift
	for arg in "$@"; do names "$arg"; done
	exit 0
fi
# The kernel's messages stay off the console: the GPU driver prints a dozen
# lines for each channel error, and the serial port carries the results.
dmesg -n 1 2>/dev/null
cd "$img/deqp-$m" || exit 1
export LD_LIBRARY_PATH=$img/deqp-$m/lib:/lib:/usr/lib
export EGL_PLATFORM=surfaceless MESA_SHADER_CACHE_DISABLE=true HOME=/tmp
for arg in "$@"; do
	names "$arg" >/tmp/gz15b-left.txt
	[ -s /tmp/gz15b-left.txt ] || { echo "@E no case is named $arg"; continue; }
	: >/tmp/gz15b-results.txt
	while [ -s /tmp/gz15b-left.txt ]; do
		./deqp-$m --deqp-caselist-file=/tmp/gz15b-left.txt \
			--deqp-surface-type=pbuffer --deqp-surface-width="${GZ15B_SIZE:-64}" \
			--deqp-surface-height="${GZ15B_SIZE:-64}" --deqp-log-filename=/tmp/gz15b.qpa \
			--deqp-log-images=disable --deqp-log-shader-sources=disable \
			--deqp-watchdog=disable \
			${GZ15B_CONFIG:+--deqp-gl-config-name=$GZ15B_CONFIG} >/tmp/gz15b.out 2>&1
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
		' /tmp/gz15b.out >/tmp/gz15b-run.txt
		if [ ! -s /tmp/gz15b-run.txt ]; then
			echo "@T deqp-$m reached no case (exit $status):"
			tail -n 20 /tmp/gz15b.out | sed 's/^/@T /'
			awk '{ print "NotRun", $0, "deqp reached no case" }' /tmp/gz15b-left.txt >>/tmp/gz15b-results.txt
			break
		fi
		cat /tmp/gz15b-run.txt >>/tmp/gz15b-results.txt
		awk '
			/^#beginTestCaseResult / { name = $2; n = 0; next }
			name != "" && /<Text>/ && /[Ee]rror|ERROR|[Ee]xpected|Mismatch/ && n < 8 {
				line = $0; sub(/^.*<Text>/, "", line); sub(/<\/Text>.*$/, "", line)
				print "@Q", name, line
				n++
			}
		' /tmp/gz15b.qpa 2>/dev/null
		# The cases that have no line yet, in the order of the list.
		awk 'NR == FNR { done[$2] = 1; next } !($0 in done)' \
			/tmp/gz15b-run.txt /tmp/gz15b-left.txt >/tmp/gz15b-next.txt
		mv /tmp/gz15b-next.txt /tmp/gz15b-left.txt
	done
	awk '$1 != "Pass" { print "@R", $0 }' /tmp/gz15b-results.txt
	awk -v arg="$arg" '
		{ count[$1]++; total++ }
		END {
			line = "@C " arg " " total
			for (kind in count) line = line " " kind "=" count[kind]
			print line
		}
	' /tmp/gz15b-results.txt
done
echo "@D gz15b done"
