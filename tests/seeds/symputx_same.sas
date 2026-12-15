data _null_;
  set sashelp.class end=eof;
  if eof then call symputx('nobs', _n_);
  if eof then put "NOTE: &nobs"; /*@symputx_same_step*/
run;
