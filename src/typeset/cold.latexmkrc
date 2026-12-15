# In a fresh, graphics-heavy project, resolve labels before writing the PDF.
# A new BibTeX result can require one more pass to write its citation keys.
if (defined &add_hook) {
    my ($pass, $saved, $bib) = (0);
    my $restore = add_hook('after_xlatex_analysis', sub {
        return 0 unless defined $saved;
        ${$main::Pext_cmd} = $saved;
        undef $saved;
        ${$main::Pout_of_date} ||= 'write the full PDF';
        my %info = @_;
        my $base = $info{root_name};
        my $aux = $info{aux_main};
        my $out = ".lowerleaf/$base.bbl";
        return 0 unless $pass == 1 && $aux eq ".lowerleaf/$base.aux" &&
            !-e "$base.bbl" && !-e $out && -f $aux && -s $aux < 2_097_152;
        open my $fh, '<:raw', $aux or return 0;
        my $text = do { local $/; <$fh> };
        close $fh;
        $bib = $out if $text && $text =~ /^\\citation\{/m && $text =~ /^\\bibdata\{/m;
        return 0;
    });
    if ($restore) {
        add_hook('before_xlatex', sub {
            my %info = @_;
            ++$pass;
            return 0 unless $pass == 1 || ($pass == 2 && defined $bib && -s $bib);
            my $base = $info{root_name} // '';
            return 0 unless ($info{rule} // '') eq 'pdflatex' && $base =~ /\A[\w.-]+\z/ &&
                ($info{dest} // '') eq ".lowerleaf/$base.pdf" && !-e $info{dest} &&
                ref($main::Pext_cmd) eq 'SCALAR' && ref($main::Pout_of_date) eq 'SCALAR' &&
                (${$main::Pext_cmd} // '') =~ /\Apdflatex /;
            $saved = ${$main::Pext_cmd};
            ${$main::Pext_cmd} =~ s/\Apdflatex /pdflatex -draftmode /;
            return 0;
        });
    }
}
