/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_vitals.sas
* Purpose  : Table 14.3.6 Vital signs: value and change from baseline by visit
* Input    : adam.advs
* Output   : t_14_3_6.pdf
*****************************************************************************/

%include "setup.sas";

proc sort data=adam.advs out=advs;
  by paramcd param avisitn avisit trt01an;
  where anl01fl = "Y" and paramcd in ("SYSBP" "DIABP" "PULSE" "WEIGHT");
run;

proc means data=advs noprint;
  by paramcd param avisitn avisit trt01an;
  var aval chg;
  output out=stat n=n_aval n_chg mean=mean_aval mean_chg std=sd_aval sd_chg;
run;

data stat2;
  set stat;
  length value change $30;
  array mn{2} mean_aval mean_chg;
  array sd{2} sd_aval sd_chg;
  array nn{2} n_aval n_chg;
  array out{2} $30 value change;
  do i = 1 to 2;
    if nn{i} > 0 then
      out{i} = catx(" ", strip(put(mn{i}, 8.1)), cats("(", put(sd{i}, 8.2), ")"));
    else out{i} = "-";
  end;
  drop i _type_ _freq_;
run;

/* Carry the baseline mean forward for the sparkline column */
data stat3;
  set stat2;
  by paramcd param avisitn;
  retain blmean;
  if first.paramcd then blmean = .;
  if avisitn = 0 and first.avisitn then blmean = mean_aval;
  if n(blmean, mean_aval) = 2 then delta = mean_aval - blmean;
run;

ods escapechar = "^";
ods listing close;
ods pdf file="&outpath/t_14_3_6.pdf" style=journal;

title1 "Study &studyid";
title2 "Table 14.3.6 Vital Signs by Visit - Safety Population";
footnote1 "Delta is the difference of the arm mean from the first baseline mean.";

proc report data=stat3 nowd split="|";
  by paramcd param;
  column avisitn avisit trt01an n_aval value change delta;
  define avisitn / order noprint order=internal;
  define avisit  / order "Visit";
  define trt01an / order "Treatment" format=trtfmt. order=internal;
  define n_aval  / display "n";
  define value   / display "Value|Mean (SD)";
  define change  / display "Change|Mean (SD)";
  define delta   / analysis mean "Delta" format=8.1;

  compute after avisitn;
    line " ";
  endcomp;
run;

ods pdf close;
ods listing;
title;
footnote;
