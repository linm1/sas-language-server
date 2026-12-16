/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_disposition.sas
* Purpose  : Table 14.1.2 Subject disposition
* Input    : adam.adsl
* Output   : t_14_1_2.rtf
*****************************************************************************/

%include "setup.sas";

data adsl;
  set adam.adsl;
  where ittfl = "Y";
  output;
  trt01pn = 4;
  output;
run;

proc sql noprint;
  select count(distinct usubjid)
    into :d1 - :d4
    from adsl
    group by trt01pn
    order by trt01pn;
quit;

data rows;
  length rowlabel $80;
  set adsl;
  grp = 1; rowlabel = "Randomised";                  output;
  if saffl = "Y" then do;
    grp = 2; rowlabel = "Treated (safety population)"; output;
  end;
  if complfl = "Y" then do;
    grp = 3; rowlabel = "Completed the study";         output;
  end;
  if eosstt = "DISCONTINUED" then do;
    grp = 4; rowlabel = "Discontinued the study";      output;
    grp = 5; rowlabel = "  " || propcase(dcsreas);     output;
  end;
  keep usubjid trt01pn grp rowlabel;
run;

proc freq data=rows noprint;
  tables grp * rowlabel * trt01pn / out=cnt(drop=percent);
run;

data cnt;
  set cnt;
  length cell $20;
  array den{4} _temporary_ (&d1 &d2 &d3 &d4);
  cell = catx(" ", put(count, 4.), cats("(", put(100 * count / den{trt01pn}, 5.1), "%)"));
run;

proc sort data=cnt;
  by grp rowlabel trt01pn;
run;

proc transpose data=cnt out=wide(drop=_name_) prefix=col;
  by grp rowlabel;
  id trt01pn;
  var cell;
run;

ods escapechar = "^";
ods rtf file="&outpath/t_14_1_2.rtf" style=journal;

title1 j=l "Study &studyid" j=r "Page ^{thispage} of ^{lastpage}";
title2 j=c "Table 14.1.2 Subject Disposition";
title3 j=c "Intent-To-Treat Population";

proc report data=wide nowd split="|" missing style(column)={asis=on};
  column grp rowlabel col1 col2 col3 col4;
  define grp      / order noprint order=internal;
  define rowlabel / display "Disposition";
  define col1     / display "&trt1|(N=&d1)";
  define col2     / display "&trt2|(N=&d2)";
  define col3     / display "&trt3|(N=&d3)";
  define col4     / display "Total|(N=&d4)";

  compute col4;
    if missing(col4) then col4 = "   0";
  endcomp;
run;

ods rtf close;
title;
