/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_medhist.sas
* Purpose  : Table 14.1.3 Medical history by body system
* Input    : adam.admh adam.adsl
* Output   : t_14_1_3.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_count.sas";
%include "macros/m_util.sas";

%m_trtmeta(data=adam.adsl, trtvar=trt01an, prefix=nm, where=%str(saffl = "Y"));

data mh;
  set adam.admh;
  where saffl = "Y" and aoccsfl = "Y";
  length bodsys $100;
  bodsys = coalescec(mhbodsys, "UNCODED");
run;

proc freq data=mh noprint;
  tables bodsys * trt01an / out=cnt(drop=percent);
run;

proc transpose data=cnt out=wide(drop=_name_ _label_) prefix=n;
  by bodsys;
  id trt01an;
  var count;
run;

data final;
  length col1-col3 $20;
  set wide;
  array num{3} n1-n3;
  array col{3} col1-col3;
  array big{3} _temporary_ (&nm1 &nm2 &nm3);
  do i = 1 to dim(num);
    num{i} = sum(num{i}, 0);
    col{i} = catx(" ", put(num{i}, 4.), cats("(", put(100 * num{i} / big{i}, 5.1), "%)"));
  end;
  total = sum(of n1-n3);
  drop i;
run;

proc sort data=final;
  by descending total bodsys;
run;

ods escapechar = "^";
ods rtf file="&outpath/t_14_1_3.rtf" style=journal bodytitle;

title1 j=l "Study &studyid" j=r "Page ^{thispage} of ^{lastpage}";
title2 j=c "Table 14.1.3 Medical History by Body System";
title3 j=c "Safety Population";

proc report data=final nowd split="|";
  column total bodsys col1 col2 col3;
  define total  / order order=internal descending noprint;
  define bodsys / display "Body System" style(column)={cellwidth=40%};
  define col1   / display "&trt1|(N=&nm1)";
  define col2   / display "&trt2|(N=&nm2)";
  define col3   / display "&trt3|(N=&nm3)";
run;

ods rtf close;
title;
