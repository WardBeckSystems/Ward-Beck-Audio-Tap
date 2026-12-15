#!/usr/bin/env perl
# Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
# Copies the setup manual into a package and writes the Tap's version in it (Ward-Beck-Audio-Tap#47).
#
# Why: the pages had the version typed by hand and stayed at an old one for many releases. In the repository each
# place is an element that carries data-tap-version, with words that read well as they are; a package has the number.
#
# Reads:  SRC/ (docs/manual); CARGO_TOML, [workspace.package] version: the version that the binary reports.
# Writes: DEST/ (made new; it must not exist), a copy of SRC. In the .html files
#         <span data-tap-version>shown in each download</span> becomes <span class="tap-version">26.12.12</span>
#         (and the same with <tspan> in a picture).
# Exit:   not 0 when there is no version, when a page in @WITH_VERSION has no place for it, or when a placeholder is left.
# Usage:  perl .github/scripts/package-manual.pl docs/manual Cargo.toml dist/<package>/manual
# Needs:  perl only (Linux, macOS and Git Bash on Windows have it; a checkout with CRLF is fine).
use strict;
use warnings;
use File::Copy qw(copy);

my @WITH_VERSION = qw(index.html linux.html windows.html macos.html);

die "usage: package-manual.pl SRC CARGO_TOML DEST\n" unless @ARGV == 3;
my ($src, $cargo, $dest) = @ARGV;

sub slurp {
    my ($path) = @_;
    open(my $fh, '<:raw', $path) or die "package-manual: $path: $!\n";
    local $/;
    my $text = <$fh>;
    return defined $text ? $text : '';
}

my ($version) = slurp($cargo) =~ /^\[workspace\.package\][^\[]*?^version\s*=\s*"([^"]+)"/ms;
die "package-manual: no [workspace.package] version in $cargo\n" unless $version;

opendir(my $dir, $src) or die "package-manual: $src: $!\n";
my @names = sort grep { !/^\./ } readdir $dir;
mkdir $dest or die "package-manual: $dest: $!\n";

my (%filled, @left);
for my $name (@names) {
    die "package-manual: $src/$name is a folder; this script copies files only\n" if -d "$src/$name";
    if ($name !~ /\.html$/) {
        copy("$src/$name", "$dest/$name") or die "package-manual: $name: $!\n";
        next;
    }
    my $text = slurp("$src/$name");
    $filled{$name} = ($text =~ s{<(span|tspan) data-tap-version>[^<]*</\1>}{<$1 class="tap-version">$version</$1>}g) || 0;
    push @left, $name if $text =~ /data-tap-version/;
    open(my $out, '>:raw', "$dest/$name") or die "package-manual: $dest/$name: $!\n";
    print {$out} $text;
    close($out) or die "package-manual: $dest/$name: $!\n";
}

die "package-manual: a version placeholder is left in: @left\n" if @left;
my @none = grep { !$filled{$_} } @WITH_VERSION;
die "package-manual: no version placeholder in: @none\n" if @none;
print "Manual for $version: ", join(', ', map { "$_ ($filled{$_})" } grep { $filled{$_} } sort keys %filled), "\n";
