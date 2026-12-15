# Ask the same kpsewhich for the active search path and a local hit.
# latexmk may put its private output directory ahead of the project.
if ($^O eq 'MSWin32' && defined &main::kpsewhich && defined &main::find_files
    && !defined prototype(\&main::kpsewhich)) {
    my $lookup = \&main::kpsewhich;
    no warnings 'redefine';
    *main::kpsewhich = sub {
        if (@_ == 2 && wantarray && ($main::kpsewhich // '') eq 'kpsewhich %S'
            && ((caller(1))[3] // '') eq 'main::find_files'
            && $_[0] =~ /\A-format=(bib|bst)\z/) {
            my ($format, $name) = ($1, $_[1]);
            my $file = $format eq 'bib' ? $name : "$name.bst";
            if ($file =~ /\A[A-Za-z0-9][A-Za-z0-9_-]{0,150}\.\Q$format\E\z/
                && !grep({ exists $ENV{$_} } qw(TEXMFDBS KPSE_DOT TEXBIB BSTINPUTS))
                && (!exists $ENV{BIBINPUTS} || $ENV{BIBINPUTS} eq '.lowerleaf;')
                && -f $file && -r _ && !-l $file) {
                local $ENV{TEXMFDBS} = '$SELFAUTOLOC';
                my @hit = $lookup->("-show-path=$format", @_);
                return ($hit[1]) if @hit == 2 && $hit[0] =~ /\A(?:\.lowerleaf;)?\.;/ && $hit[1] eq "./$file";
            }
        }
        return $lookup->(@_);
    };
}
