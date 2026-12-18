# Sourced by asahi-linux.sh, not run.
#
# asahi_fetch <url> <file> <sha256>: make <file> the pinned download of <url>.
# A copy of the same name in a sibling directory, another stage of the same
# cache, is linked (or copied) when its sha256 matches, so that the stages
# that build the same pinned source download it once: GitHub answers a
# repeated archive download with 429 (the group test of next at 8e60bd24).
asahi_fetch() {
	local url=$1 file=$2 sum=$3 name parent other
	if echo "$sum  $file" | sha256sum -c --status 2>/dev/null; then
		return 0
	fi
	name=$(basename "$file")
	parent=$(dirname "$(dirname "$file")")
	for other in "$parent"/*/"$name"; do
		[ -f "$other" ] && [ ! "$other" -ef "$file" ] || continue
		if echo "$sum  $other" | sha256sum -c --status 2>/dev/null; then
			[ -n "$file" ] && [ "$file" != / ] || return 1
			rm -f -- "$file"
			ln -- "$other" "$file" 2>/dev/null || cp -- "$other" "$file"
			return 0
		fi
	done
	[ -n "$file" ] && [ "$file" != / ] || return 1
	curl -sSfL -o "$file.part" "$url"
	if ! echo "$sum  $file.part" | sha256sum -c --status; then
		echo "asahi-linux: the sha256 of $url is not the pinned one" >&2
		rm -f -- "$file.part"
		return 1
	fi
	mv -- "$file.part" "$file"
}
