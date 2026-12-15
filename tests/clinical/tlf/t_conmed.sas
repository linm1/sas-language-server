/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_conmed.sas
* Purpose  : Table 14.1.5 Concomitant medications by class and preferred name
* Input    : adam.adcm adam.adsl
* Output   : t_14_1_5.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_count.sas";
%include "macros/m_rtf.sas";

%m_count(data=adam.adsl, mvar=n1, where=%str(saffl = "Y" and trt01an = 1));
%m_count(data=adam.adsl, mvar=n2, where=%str(saffl = "Y" and trt01an = 2));
%m_count(data=adam.adsl, mvar=n3, where=%str(saffl = "Y" and trt01an = 3));

proc sort data=adam.adcm out=cm(keep=usubjid trt01an cmclass cmdecod) nodupkey;
  by usubjid cmclass cmdecod;
  where confl = "Y";
run;

proc sort data=cm out=cmclass nodupkey;
  by usubjid cmclass;
run;

proc freq data=cmclass noprint;
  tables cmclass * trt01an / out=f_class(drop=percent);
run;

proc freq data=cm noprint;
  tables cmclass * cmdecod * trt01an / out=f_pt(drop=percent);
run;

data both;
  length cmdecod $200;
  set f_class(in=a) f_pt;
  if a then cmdecod = " ";
run;

proc sort data=both;
  by cmclass cmdecod trt01an;
run;

proc transpose data=both out=wide(drop=_name_ _label_) prefix=n;
  by cmclass cmdecod;
  id trt01an;
  var count;
run;

data final;
  set wide;
  by cmclass;
  length term $200 col1-col3 $20;
  array num{3} n1-n3;
  array big{3} _temporary_ (&n1 &n2 &n3);
  array col{3} $20 col1-col3;
  do i = 1 to 3;
    if missing(num{i}) then num{i} = 0;
    col{i} = catx(" ", put(num{i}, 4.), cats("(", put(100 * num{i} / big{i}, 5.1), ")"));
  end;
  if first.cmclass then term = cmclass;
  else term = "  " || cmdecod;
  drop i;
run;

%m_rtf_open(file=t_14_1_5, title=Table 14.1.5 Concomitant Medications);

proc report data=final nowd split="|" style(column)={asis=on};
  column cmclass cmdecod term col1 col2 col3;
  define cmclass / order noprint;
  define cmdecod / order noprint;
  define term    / display "Class|  Preferred Name";
  define col1    / display "&trt1|(N=&n1)";
  define col2    / display "&trt2|(N=&n2)";
  define col3    / display "&trt3|(N=&n3)";
  compute after cmclass;
    line " ";
  endcomp;
run;

%m_rtf_close;
