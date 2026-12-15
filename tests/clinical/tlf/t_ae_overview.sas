/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_ae_overview.sas
* Purpose  : Table 14.3.0 Overview of treatment emergent adverse events
* Input    : adam.adsl adam.adae
* Output   : t_14_3_0.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_count.sas";

%macro overrow(where=, label=, order=);
  %local i;
  %do i = 1 %to &ntrt;
    %m_count(data=adam.adae, mvar=x&i,
             where=%str(trtemfl = "Y" and saffl = "Y" and trt01an = &i and (&where)));
  %end;

  data r&order;
    length rowlabel $80 col1-col3 $20;
    array big{3} _temporary_ (&n1 &n2 &n3);
    array x{3} _temporary_ (&x1 &x2 &x3);
    array col{3} $20 col1-col3;
    ord = &order;
    rowlabel = "&label";
    do k = 1 to 3;
      col{k} = catx(" ", put(x{k}, 4.), cats("(", put(100 * x{k} / big{k}, 5.1), "%)"));
    end;
    drop k;
  run;
%mend overrow;

%m_count(data=adam.adsl, mvar=n1, where=%str(saffl = "Y" and trt01an = 1));
%m_count(data=adam.adsl, mvar=n2, where=%str(saffl = "Y" and trt01an = 2));
%m_count(data=adam.adsl, mvar=n3, where=%str(saffl = "Y" and trt01an = 3));

%overrow(where=1, label=Any TEAE, order=1);
%overrow(where=relgr1 = 1, label=Any related TEAE, order=2);
%overrow(where=aeser = "Y", label=Any serious TEAE, order=3);
%overrow(where=aesevn = 3, label=Any severe TEAE, order=4);
%overrow(where=aeacn = "DRUG WITHDRAWN", label=Any TEAE leading to withdrawal, order=5);

data final;
  set r1-r5;
run;

%let total = %eval(&n1 + &n2 + &n3);

data _null_;
  set final end=eof;
  if eof then call symputx("lastrow", rowlabel);
run;

ods escapechar = "^";
ods rtf file="&outpath/t_14_3_0.rtf" style=journal;

title1 "Study &studyid";
title2 "Table 14.3.0 Overview of TEAEs (N=&total)";
footnote1 "Last row: &lastrow..";

proc report data=final nowd split="|";
  column ord rowlabel col1 col2 col3;
  define ord      / order noprint order=internal;
  define rowlabel / display "Category";
  define col1     / display "&trt1|(N=&n1)";
  define col2     / display "&trt2|(N=&n2)";
  define col3     / display "&trt3|(N=&n3)";
run;

ods rtf close;
title;
footnote;
