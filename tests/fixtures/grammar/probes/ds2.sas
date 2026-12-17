proc ds2; data out/overwrite=yes; dcl double z; method run(); set in; z = x * 2; end; enddata; run; quit;
