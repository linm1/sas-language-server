%macro report(data=);
  proc print data=&data;
  run;
%mend reprot; /*@mend_name_mismatch*/
