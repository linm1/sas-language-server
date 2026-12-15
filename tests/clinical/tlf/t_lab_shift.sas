/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_lab_shift.sas
* Purpose  : Table 14.3.4 Laboratory shift from baseline to worst value
* Input    : adam.adlb adam.adsl
* Output   : t_14_3_4.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_shift.sas";
%include "macros/m_util.sas";

%m_trtmeta(data=adam.adsl, trtvar=trt01an, prefix=ns, where=%str(saffl = "Y"));

data adlb;
  set adam.adlb;
  where saffl = "Y" and anl01fl = "Y";
  if missing(bnrind) then bnrind = "NORMAL";
run;

proc sql noprint;
  select distinct paramcd
    into :plist separated by " "
    from adlb;
  %let nparam = &sqlobs;
quit;

/* One shift data set per parameter */
%macro allshift;
  %local i param;
  %do i = 1 %to &nparam;
    %let param = %scan(&plist, &i, %str( ));
    %m_shift(data=adlb, param=&param, out=shift&i);
  %end;
%mend allshift;

%allshift;

data shifts;
  length paramcd $8 bnrind $8 cl cn ch $8;
  set shift:;
  array post{3} post_low post_normal post_high;
  array c{3} $8 cl cn ch;
  do i = 1 to 3;
    c{i} = strip(put(coalesce(post{i}, 0), 4.));
  end;
  select (bnrind);
    when ("LOW")    bord = 1;
    when ("NORMAL") bord = 2;
    when ("HIGH")   bord = 3;
    otherwise       bord = 4;
  end;
  drop i post_low post_normal post_high;
run;

proc sort data=shifts;
  by paramcd trt01an bord;
run;

ods escapechar = "^";
ods rtf file="&outpath/t_14_3_4.rtf" style=journal bodytitle;

title1 j=l "Study &studyid" j=r "Page ^{thispage} of ^{lastpage}";
title2 j=c "Table 14.3.4 Shift from Baseline to Worst Post-Baseline Value";
title3 j=c "Safety Population";
footnote1 j=l "Worst value: largest relative distance outside the reference range.";

proc report data=shifts nowd missing split="|";
  by paramcd;
  column trt01an bord bnrind cl cn ch;
  define trt01an / order "Treatment" format=trtfmt. order=internal;
  define bord    / order noprint order=internal;
  define bnrind  / display "Baseline" format=$nrindf.;
  define cl      / display "Low";
  define cn      / display "Normal";
  define ch      / display "High";

  compute after trt01an;
    line " ";
  endcomp;
run;

ods rtf close;
title;
footnote;
