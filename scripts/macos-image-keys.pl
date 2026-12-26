#!/usr/bin/perl
# Get what a build of a macOS template needs from Apple, on a real Mac: the
# restore image of a release, and the keys of its encrypted images as a host
# configuration of vmlab. The manual describes it on the page "macOS image
# keys" (docs/manual/pages/guide/macos-image-keys.wcl).
#
# It uses what macOS brings along (perl with its own modules, curl, openssl),
# needs no sudo, and changes nothing on the Mac but the image and the one
# file with the keys. It prints no key, and sends Apple nothing about the Mac.
#
# Where a key comes from: an encrypted image is an Apple Encrypted Archive.
# Its start, which is not encrypted, names a key file on a public server of
# Apple and holds the key of the archive, wrapped for that key file with HPKE
# (RFC 9180, base mode, DHKEM(P-256, HKDF-SHA256), HKDF-SHA256, AES-256-GCM).
# The script gets the key file with one request, unwraps the key and checks
# it against the archive. The public descriptions of the format are named in
# hv/crates/vmlab-hv-firmware/src/apple/aea.rs.

use strict;
use warnings;

use Compress::Raw::Zlib;
use Digest::SHA qw(hmac_sha256);
use Fcntl qw(O_CREAT O_EXCL O_WRONLY);
use File::Basename qw(dirname);
use File::Temp qw(tempdir);
use Getopt::Long;
use JSON::PP ();
use MIME::Base64 qw(decode_base64 encode_base64);

# The restore images, as hv/apple-assets/MANIFEST.toml records them (a test
# compares the two): address, size in bytes, SHA-256.
my %RELEASES = (
    '13.5' => {
        url => 'https://updates.cdn-apple.com/2023SummerFCS/fullrestores/032-69606/D3E05CDF-E105-434C-A4A1-4E3DC7668DD0/UniversalMac_13.5_22G74_Restore.ipsw',
        size => 12893195726,
        sha256 => 'a42a5ba126a4a35bae9f3dcd64565abc2232e9f3954c658cf5cab5bd92f9d191',
    },
    '27.3.1' => {
        url => 'https://updates.cdn-apple.com/2026FallFCS/b4fd2908-58c9-4027-b19b-0a631089ba22/UniversalMac_27.3.1_26C91_Restore.ipsw',
        size => 25731481818,
        sha256 => '92b0957141a4685d6beed7c9b8c58b2384ca18c28c3bac627b0aa9e0c45845e8',
    },
);
# The machine that vmlab builds for, and the images that its disk needs: the
# key of the build manifest and the name in the host configuration.
my $BOARD = 'j274ap';
my @IMAGES = (
    ['OS', 'system'],
    ['Cryptex1,SystemOS', 'os-cryptex'],
    ['Cryptex1,AppOS', 'app-cryptex'],
);

my $KEY_HOST = 'wkms-public.apple.com';
my $URL_FIELD = 'com.apple.wkms.fcs-key-url';
my $RESPONSE_FIELD = 'com.apple.wkms.fcs-response';
my $MAX_REDIRECTS = 5;
my $MAX_KEY_FILE = 1 << 16;
# The most bytes that are read of the directory of the image, of its build
# manifest (packed and unpacked) and of the start of an archive.
my $MAX_DIRECTORY = 1 << 24;
my $MAX_MANIFEST = 1 << 27;
my $MAX_FIELDS = 1 << 20;
# How much one request to the server of the image asks for at least.
my $CHUNK = 1 << 16;
# What stays free on the volume beside the image.
my $SPARE = 1 << 30;

my $USAGE = <<"END";
usage: perl macos-image-keys.pl [--keys-only] [--image FILE] [--out FILE] RELEASE

Get the macOS restore image of RELEASE (@{[join ' or ', sort keys %RELEASES]}) and the keys of its
encrypted images, on a Mac.

  --keys-only   write the keys alone and do not download the image
  --image FILE  the restore image (default: macos-RELEASE-restore.ipsw)
  --out FILE    the file with the keys (default: vmlab-image-keys-RELEASE.wcl)
END

my ($tmp, $made);
my $read = 0;

$SIG{$_} = sub { exit 130 } for qw(HUP INT TERM);
END {
    # A file with the keys that did not get finished.
    unlink $made if defined $made;
}

sub fail { die "macos-image-keys: $_[0]\n" }

sub say_line { print "$_[0]\n" }

# --- programs ---

# The output of a program, and whether it ended well.
sub output_of {
    my @command = @_;
    open my $pipe, '-|', @command or fail("cannot start $command[0]: $!");
    binmode $pipe;
    my $out = do { local $/; <$pipe> };
    my $ok = close $pipe;
    return (defined $out ? $out : '', $ok);
}

sub write_new {
    my ($path, $bytes) = @_;
    sysopen my $file, $path, O_WRONLY | O_CREAT | O_EXCL, 0600
        or fail("cannot create $path: $!");
    binmode $file;
    print {$file} $bytes or fail("cannot write $path: $!");
    close $file or fail("cannot write $path: $!");
}

sub slurp {
    my ($path) = @_;
    open my $file, '<:raw', $path or fail("cannot read $path: $!");
    local $/;
    my $bytes = <$file>;
    return defined $bytes ? $bytes : '';
}

# Run curl for the https address $url with the options %more, and nothing of
# ~/.curlrc. The options go through a private file, so no address of a key
# is in the list of processes. No name of a program and no cookie is sent,
# and a redirect is not followed. The status and where a redirect leads.
my $requests = 0;

sub curl {
    my ($url, %more) = @_;
    $url =~ m{\Ahttps://[!-~]+\z} && $url !~ /["\\]/ or fail('an address that is not https');
    my %options = (
        'url' => $url,
        'proto' => '=https',
        'user-agent' => '',
        'connect-timeout' => 30,
        'write-out' => '%{http_code} %{redirect_url}',
        %more,
    );
    my $config = "$tmp/request" . $requests++;
    write_new($config, join '', map { defined $options{$_} ? "$_ = \"$options{$_}\"\n" : "$_\n" }
        sort keys %options);
    my @quiet = exists $more{'continue-at'} ? () : ('-sS');
    my ($out, $ok) = output_of('curl', '-q', @quiet, '-K', $config);
    unlink $config;
    my ($status, $to) = $out =~ /(\d{3}) (\S*)\s*\z/;
    return ($ok, defined $status ? $status : 0, defined $to ? $to : '');
}

# --- the restore image ---

sub check_image {
    my ($path, $release) = @_;
    my $size = -s $path || 0;
    $size == $release->{size}
        or fail("$path has $size bytes, and the published image has $release->{size}. Remove it "
            . 'or name another file with --image');
    say_line("Checking the SHA-256 of $path. This takes a few minutes.");
    my $sum = Digest::SHA->new(256)->addfile($path, 'b')->hexdigest;
    $sum eq $release->{sha256}
        or fail("$path does not have the published SHA-256: it is damaged or another file. "
            . 'Remove it and run the script again');
}

# The image at $path, checked: the one that is there, or a download. A
# download that was cut goes on where it stopped.
sub get_image {
    my ($path, $release) = @_;
    if (-e $path || -l $path) {
        say_line("$path is there already.");
        return check_image($path, $release);
    }
    my $part = "$path.part";
    my $have = -s $part || 0;
    my $left = $release->{size} - $have;
    $left >= 0 or fail("$part is larger than the published image. Remove it");
    if ($left > 0) {
        my $dir = dirname($path);
        my ($df) = output_of('df', '-kP', $dir);
        my ($free) = $df =~ /^\S.*?\s\d+\s+\d+\s+(\d+)\s+\d+%/m
            or fail("cannot read the free space of $dir");
        $free *= 1024;
        my $need = $left + $SPARE;
        $free >= $need
            or fail("$dir has $free bytes free, and the image needs $need: $left that are still "
                . "to be downloaded and $SPARE to spare. Free some space or name a file on "
                . 'another volume with --image');
        say_line($have ? "Going on with $part: $left bytes are left."
            : "Downloading $left bytes from Apple.");
        my ($ok, $status) = curl($release->{url}, 'output' => $part, 'continue-at' => '-',
            'fail' => undef);
        $ok or fail("the download stopped (status $status). Run the script again: it goes on "
            . 'where it stopped');
    }
    check_image($part, $release);
    -e $path and fail("$path appeared during the download. The new image is $part");
    rename $part, $path or fail("cannot rename $part: $!");
}

# A reader of the image: a function that gives $length bytes at $offset, from
# the file at $path or with range requests to the server of Apple.
sub image_reader {
    my ($path, $release) = @_;
    my $fetch;
    if (defined $path) {
        open my $file, '<:raw', $path or fail("cannot read $path: $!");
        $fetch = sub {
            my ($offset, $length) = @_;
            seek $file, $offset, 0 or fail("cannot read $path: $!");
            my $got = read($file, my $bytes, $length);
            defined $got or fail("cannot read $path: $!");
            return $bytes;
        };
    } else {
        $fetch = sub {
            my ($offset, $length) = @_;
            my $to = "$tmp/part";
            my $last = $offset + $length - 1;
            my ($ok, $status) = curl($release->{url}, 'range' => "$offset-$last", 'output' => $to,
                'max-time' => 600);
            $ok && $status == 206
                or fail("the server of the image gave no part of it (status $status)");
            my $bytes = slurp($to);
            unlink $to;
            return $bytes;
        };
    }
    my ($start, $buffer) = (0, '');
    return sub {
        my ($offset, $length) = @_;
        $offset >= 0 && $length >= 0 && $offset + $length <= $release->{size}
            or fail('the restore image is damaged: a part of it lies outside of the file');
        if ($offset < $start || $offset + $length > $start + length $buffer) {
            my $want = $length > $CHUNK ? $length : $CHUNK;
            $want = $release->{size} - $offset if $offset + $want > $release->{size};
            $buffer = $fetch->($offset, $want);
            length $buffer == $want or fail('a part of the restore image is cut');
            $read += $want;
            $start = $offset;
        }
        return substr $buffer, $offset - $start, $length;
    };
}

# The directory of the zip archive (ZIP64 too): each member by its name.
sub members {
    my ($at, $size) = @_;
    my $damaged = 'the directory of the restore image is damaged';
    my $tail = $size < 65557 ? $size : 65557;
    my $end = $at->($size - $tail, $tail);
    my $record = rindex $end, "PK\5\6";
    $record >= 0 && $record + 22 <= $tail or fail('the file is no zip archive');
    my ($length, $offset) = unpack 'x12 V V', substr $end, $record, 22;
    if ($record >= 20 && substr($end, $record - 20, 4) eq "PK\6\7") {
        my $large = $at->(unpack('x8 Q<', substr $end, $record - 20, 20), 56);
        substr($large, 0, 4) eq "PK\6\6" or fail($damaged);
        ($length, $offset) = unpack 'x40 Q< Q<', $large;
    }
    $length <= $MAX_DIRECTORY or fail($damaged);
    my $directory = $at->($offset, $length);
    my %members;
    for (my $pos = 0; $pos < $length;) {
        $pos + 46 <= $length && substr($directory, $pos, 4) eq "PK\1\2" or fail($damaged);
        my ($method, $packed, $whole, $name, $extra, $comment, $local) =
            unpack 'x10 v x8 V V v v v x8 V', substr $directory, $pos, 46;
        $pos + 46 + $name + $extra <= $length or fail($damaged);
        my $key = substr $directory, $pos + 46, $name;
        my $fields = substr $directory, $pos + 46 + $name, $extra;
        while (length $fields >= 4) {
            my ($id, $bytes) = unpack 'v v', $fields;
            if ($id == 1) {
                my @large = unpack 'Q<*', substr $fields, 4, $bytes;
                for my $value ($whole, $packed, $local) {
                    next if $value != 0xffffffff;
                    @large or fail($damaged);
                    $value = shift @large;
                }
            }
            $fields = length $fields > 4 + $bytes ? substr $fields, 4 + $bytes : '';
        }
        $members{$key} = {method => $method, packed => $packed, size => $whole, at => $local};
        $pos += 46 + $name + $extra + $comment;
    }
    return \%members;
}

# The first $want bytes of a member, or all of it where it is shorter.
sub member_start {
    my ($at, $members, $name, $want) = @_;
    my $member = $members->{$name} or fail("the restore image has no $name");
    my $head = $at->($member->{at}, 30);
    substr($head, 0, 4) eq "PK\3\4" or fail("the header of $name is damaged");
    my ($n, $extra) = unpack 'x26 v v', $head;
    my $data = $member->{at} + 30 + $n + $extra;
    $want = $member->{size} if $want > $member->{size};
    return $at->($data, $want) if $member->{method} == 0;
    $member->{method} == 8 or fail("$name is packed in a way that is not read");
    # Deflate makes its output at most 5 bytes longer for each 16 KiB.
    my $packed = $want + 1024 + ($want >> 10);
    $packed = $member->{packed} if $packed > $member->{packed};
    my $input = $at->($data, $packed);
    my ($inflate) = Compress::Raw::Zlib::Inflate->new(-WindowBits => -MAX_WBITS(),
        -LimitOutput => 1, -Bufsize => 1 << 20);
    my $out = '';
    while (length $out < $want) {
        my $before = length $out;
        my $status = $inflate->inflate($input, my $more);
        $out .= $more if defined $more;
        last if $status == Z_STREAM_END;
        ($status == Z_OK || $status == Z_BUF_ERROR) && length $out > $before
            or fail("$name is damaged");
    }
    length $out >= $want or fail("$name is damaged");
    return substr $out, 0, $want;
}

# --- the build manifest ---

# The next value of the property list at pos($$xml): a hash, a list or a
# text. Data and numbers keep their text, since none of them is used.
sub plist_value {
    my ($xml, $depth, $keep) = @_;
    $depth < 32 or fail('the build manifest is nested too deep');
    $$xml =~ m{\G\s*(?:<!--.*?-->\s*)*<(/?\w+)[^<>]*?(/?)>}gcs
        or fail('the build manifest is damaged');
    my ($tag, $empty) = ($1, $2);
    return (undef, 1) if $tag eq '/array' || $tag eq '/dict';
    if ($tag eq 'dict') {
        my %dict;
        until ($empty) {
            my ($key, $end) = plist_value($xml, $depth + 1);
            last if $end;
            ref $key and fail('the build manifest is damaged');
            my $inner = $depth == 0 && $key eq 'BuildIdentities' ? $BOARD : undef;
            ($dict{$key}, $end) = plist_value($xml, $depth + 1, $inner);
            $end and fail('the build manifest is damaged');
        }
        return \%dict;
    }
    if ($tag eq 'array') {
        my @list;
        until ($empty) {
            my ($value, $end) = plist_value($xml, $depth + 1);
            last if $end;
            # The identities of the other boards would fill the memory.
            next if defined $keep && (text_at($value, 'Info', 'DeviceClass') || '') ne $keep;
            push @list, $value;
        }
        return \@list;
    }
    return '' if $empty;
    $$xml =~ m{\G([^<]*)</\Q$tag\E>}gc or fail('the build manifest is damaged');
    my $text = $1;
    my %entity = (amp => '&', lt => '<', gt => '>', quot => '"', apos => "'");
    $text =~ s/&(\w+);/exists $entity{$1} ? $entity{$1} : "&$1;"/ge;
    return $text;
}

sub text_at {
    my ($value, @path) = @_;
    for (@path) {
        return undef unless ref $value eq 'HASH';
        $value = $value->{$_};
    }
    return ref $value ? undef : $value;
}

# The member of the restore image for each of @IMAGES that the board has.
sub images_of_board {
    my ($xml) = @_;
    $xml =~ m{\A.*?<plist[^>]*>}gcs or fail('the build manifest is no property list');
    my $root = plist_value(\$xml, 0);
    my $identities = ref $root eq 'HASH' ? $root->{BuildIdentities} : undef;
    ref $identities eq 'ARRAY' && @$identities
        or fail("the build manifest has no build identity of $BOARD");
    my @found;
    for (@IMAGES) {
        my ($key, $name) = @$_;
        my %paths = map { $_ => 1 } grep { defined }
            map { text_at($_, 'Manifest', $key, 'Info', 'Path') } @$identities;
        keys %paths < 2 or fail("the build manifest names more than one file for $key");
        push @found, [$name, keys %paths] if %paths;
    }
    return @found;
}

# --- the key of an archive ---

# The start of an Apple Encrypted Archive: what its prologue holds.
sub prologue {
    my ($at, $members, $name) = @_;
    my $start = member_start($at, $members, $name, 12);
    return undef if substr($start, 0, 4) ne 'AEA1';
    my ($word, $length) = unpack 'x4 V V', $start;
    ($word & 0xffffff) == 1 or fail("$name is an archive of another profile than 1");
    $length <= $MAX_FIELDS or fail("$name is damaged");
    my $all = member_start($at, $members, $name, 12 + $length + 144);
    length $all == 12 + $length + 144 or fail("$name is cut");
    my %archive = (word => $word, data => substr $all, 12, $length);
    @archive{qw(salt mac root first)} = unpack 'a32 a32 a48 a32', substr $all, 12 + $length;
    for (my $rest = $archive{data}; length $rest;) {
        my $size = length $rest >= 4 ? unpack 'V', $rest : 0;
        $size > 4 && $size <= length $rest or fail("the fields of $name are damaged");
        my ($field, $value) = split /\0/, substr($rest, 4, $size - 4), 2;
        push @{$archive{fields}{$field}}, defined $value ? $value : '';
        $rest = substr $rest, $size;
    }
    return \%archive;
}

sub hkdf_expand {
    my ($secret, $info, $length) = @_;
    my ($out, $block) = ('', '');
    for (my $i = 1; length $out < $length; $i++) {
        $block = hmac_sha256($block . $info . chr $i, $secret);
        $out .= $block;
    }
    return substr $out, 0, $length;
}

# Whether $key is the key of the archive: only it gives the MAC of the root
# header.
sub opens {
    my ($key, $archive) = @_;
    my $main = hkdf_expand(hmac_sha256($key, $archive->{salt}),
        'AEA_AMK' . pack('V', $archive->{word}), 32);
    my $root = hkdf_expand(hmac_sha256($main, "\0" x 32), 'AEA_RHEK', 80);
    my $with = $archive->{first} . $archive->{data};
    return hmac_sha256($with . $archive->{root} . pack('Q<', length $with), substr $root, 0, 32)
        eq $archive->{mac};
}

# One block of AES-256 (FIPS 197). The openssl of macOS takes a key only as
# an argument, which every user of the Mac could see in the list of
# processes.
my @SBOX;

sub double { return ($_[0] << 1 ^ ($_[0] & 0x80 ? 0x11b : 0)) & 0xff }

sub aes256 {
    my ($key, $block) = @_;
    if (!@SBOX) {
        my ($p, $q) = (1, 1);
        do {
            $p ^= double($p);
            $q ^= $q << $_ & 0xff for 1, 2, 4;
            $q ^= 0x09 if $q & 0x80;
            my $s = $q;
            $s ^= ($q << $_ | $q >> 8 - $_) & 0xff for 1 .. 4;
            $SBOX[$p] = $s ^ 0x63;
        } while $p != 1;
        $SBOX[0] = 0x63;
    }
    my @w = unpack '(a4)8', $key;
    my $round = 1;
    for my $i (8 .. 59) {
        my $word = $w[$i - 1];
        $word = substr($word, 1) . substr($word, 0, 1) if $i % 8 == 0;
        $word = pack 'C4', map { $SBOX[$_] } unpack 'C4', $word if $i % 4 == 0;
        if ($i % 8 == 0) {
            $word ^= pack 'C4', $round, 0, 0, 0;
            $round = double($round);
        }
        $w[$i] = $w[$i - 8] ^ $word;
    }
    $block ^= join '', @w[0 .. 3];
    for my $i (1 .. 14) {
        my @in = map { $SBOX[$_] } unpack 'C16', $block;
        my @out = map { $in[($_ + 4 * ($_ % 4)) % 16] } 0 .. 15;
        if ($i < 14) {
            for (my $c = 0; $c < 16; $c += 4) {
                my @a = @out[$c .. $c + 3];
                $out[$c + $_] = double($a[$_] ^ $a[($_ + 1) % 4]) ^ $a[($_ + 1) % 4]
                    ^ $a[($_ + 2) % 4] ^ $a[($_ + 3) % 4] for 0 .. 3;
            }
        }
        $block = pack('C16', @out) ^ join '', @w[4 * $i .. 4 * $i + 3];
    }
    return $block;
}

# The key that $response holds, wrapped for the private key in the PEM file
# $key_file. The tag of AES-GCM is not checked here: opens() is the check.
sub unwrap {
    my ($key_file, $response, $name) = @_;
    my $form = "the wrapped key of $name is not in the form that is read";
    my $json = eval { JSON::PP::decode_json($response) };
    ref $json eq 'HASH' or fail($form);
    my ($enc, $wrapped) = map { ref $_ || !defined $_ ? '' : decode_base64($_) }
        @$json{qw(enc-request wrapped-key)};
    length $enc == 65 && length $wrapped == 48 or fail($form);
    # The head of a public key of the curve P-256 (RFC 5480).
    my $head = pack 'H*', '3059301306072a8648ce3d020106082a8648ce3d030107034200';
    my ($own, $peer) = ("$tmp/own.pem", "$tmp/peer.pem");
    write_new($own, $key_file);
    write_new($peer, "-----BEGIN PUBLIC KEY-----\n" . encode_base64($head . $enc)
        . "-----END PUBLIC KEY-----\n");
    my ($public) = output_of('openssl', 'pkey', '-in', $own, '-pubout', '-outform', 'DER');
    my ($shared) = output_of('openssl', 'pkeyutl', '-derive', '-inkey', $own, '-peerkey', $peer);
    unlink $own, $peer;
    length $public == 91 && substr($public, 0, 26) eq $head && length $shared == 32
        or fail("the answer of the key server for $name is no key file");

    my $extract = sub {
        my ($suite, $salt, $label, $from) = @_;
        return hmac_sha256("HPKE-v1$suite$label$from", $salt);
    };
    my $expand = sub {
        my ($suite, $secret, $label, $info, $length) = @_;
        return hkdf_expand($secret, pack('n', $length) . "HPKE-v1$suite$label$info", $length);
    };
    my $kem = "KEM\x00\x10";
    my $hpke = "HPKE\x00\x10\x00\x01\x00\x02";
    my $secret = $expand->($kem, $extract->($kem, '', 'eae_prk', $shared), 'shared_secret',
        $enc . substr($public, 26), 32);
    my $context = "\0" . $extract->($hpke, '', 'psk_id_hash', '')
        . $extract->($hpke, '', 'info_hash', '');
    $secret = $extract->($hpke, $secret, 'secret', '');
    my $key = $expand->($hpke, $secret, 'key', $context, 32);
    my $nonce = $expand->($hpke, $secret, 'base_nonce', $context, 12);
    # The first counter block of GCM is for the tag.
    return substr($wrapped, 0, 32) ^ aes256($key, $nonce . pack 'N', 2)
        . aes256($key, $nonce . pack 'N', 3);
}

# The key file at $url: one request, whose redirects are followed to https
# addresses on hosts of apple.com and cdn-apple.com and to no other.
sub key_file {
    my ($url, $name) = @_;
    $url =~ m{\Ahttps://\Q$KEY_HOST\E/[\w./%~+=-]+\z}
        or fail("$name names a key file that is not on $KEY_HOST. No request was made");
    for (0 .. $MAX_REDIRECTS) {
        my ($host) = $url =~ m{\Ahttps://([^/?#]+)};
        my $to = "$tmp/answer";
        my ($ok, $status, $next) = curl($url, 'output' => $to, 'max-time' => 60,
            'max-filesize' => $MAX_KEY_FILE);
        my $bytes = -e $to ? slurp($to) : '';
        unlink $to;
        $ok or fail("no answer of $host for the key of $name");
        say_line("The key server $host answered $status.");
        if ($status =~ /\A3/) {
            my ($scheme, $new) = $next =~ m{\A(\w+)://([^/?#]+)};
            defined $new or fail("$host redirects to no address");
            $scheme eq 'https' && $new =~ /\A(?:[\w-]+\.)*(?:cdn-)?apple\.com\z/
                or fail("$host redirects to a server that is not one of Apple's, or not by https");
            $url = $next;
            next;
        }
        $status == 200 or fail("$host answered $status for the key of $name");
        length $bytes <= $MAX_KEY_FILE or fail("the answer of $host is no key file");
        return $bytes;
    }
    fail("the key server redirects more than $MAX_REDIRECTS times");
}

sub key_of {
    my ($archive, $name) = @_;
    my ($url, $response) = map {
        my $values = $archive->{fields}{$_};
        $values && @$values == 1 or fail("$name does not say where its key is");
        $values->[0];
    } $URL_FIELD, $RESPONSE_FIELD;
    my $key = unwrap(key_file($url, $name), $response, $name);
    opens($key, $archive) or fail("the key that Apple gave does not open $name");
    return $key;
}

# --- the run ---

sub main {
    umask 077;
    $| = 1;
    my ($keys_only, $image, $out, $help);
    GetOptions('keys-only' => \$keys_only, 'image=s' => \$image, 'out=s' => \$out,
        'help' => \$help) or die $USAGE;
    if ($help) {
        print $USAGE;
        return;
    }
    @ARGV == 1 or die $USAGE;
    my $name = $ARGV[0];
    my ($system) = output_of('uname', '-s');
    $system =~ /\ADarwin\s*\z/ or fail('this script needs a Mac: run it on macOS');
    my $release = $RELEASES{$name}
        or fail("no macOS $name here. The releases are " . join ', ', sort keys %RELEASES);
    $image = "macos-$name-restore.ipsw" unless defined $image;
    $out = "vmlab-image-keys-$name.wcl" unless defined $out;
    -e $out || -l $out
        and fail("$out is there already, and the script overwrites no file. Move it away or name "
            . 'another file with --out');
    $tmp = tempdir('vmlab-image-keys-XXXXXXXX', TMPDIR => 1, CLEANUP => 1);

    get_image($image, $release) unless $keys_only;
    my $at = image_reader($keys_only ? undef : $image, $release);
    my $members = members($at, $release->{size});
    my $manifest = $members->{'BuildManifest.plist'};
    $manifest && $manifest->{size} <= $MAX_MANIFEST
        or fail('the restore image has no build manifest that can be read');
    my $xml = member_start($at, $members, 'BuildManifest.plist', $manifest->{size});
    my @encrypted;
    for (images_of_board($xml)) {
        my ($label, $member) = @$_;
        my $archive = prologue($at, $members, $member) or next;
        push @encrypted, [$label, $archive];
    }
    say_line("Read $read of the $release->{size} bytes of the image to find its encrypted images.");
    if (!@encrypted) {
        say_line("macOS $name has no encrypted image, so vmlab needs no key. No file was written.");
        return;
    }

    # The place for the keys first: no request for a key that cannot be kept.
    sysopen my $file, $out, O_WRONLY | O_CREAT | O_EXCL, 0600 or fail("cannot create $out: $!");
    $made = $out;
    my @lines;
    for (@encrypted) {
        my ($label, $archive) = @$_;
        my $key = encode_base64(key_of($archive, $label), '');
        push @lines, "    image_key \"$name\" \"$label\" { key = \"$key\" }\n";
    }
    print {$file} <<"END" or fail("cannot write $out: $!");
// The keys of the encrypted images of macOS $name, for the host
// configuration of vmlab (~/.config/vmlab/config.wcl). Keep this file private.
import <vmlab-host.wcl>

host {
  apple {
@{[join '', @lines]}  }
}
END
    close $file or fail("cannot write $out: $!");
    undef $made;

    my $labels = join ' and ', map { "\"$_->[0]\"" } @encrypted;
    say_line("Wrote the keys of $labels to $out (mode 600).");
    print <<"END";

On the vmlab host:
END
    print <<"END" unless $keys_only;
- Copy $image there. It is the restore image of the template.
END
    print <<"END";
- Copy $out there, over a connection that you trust, and remove it from this Mac.
- Without a ~/.config/vmlab/config.wcl: make the copy that file, with mode 600.
- With one: add the image_key lines to the block apple {} inside its host {}.
  A file has one host {} and one apple {}. Add apple {} when it is missing.
- Run `vmlab validate` in a lab folder: it reads the file.
END
}

main();
