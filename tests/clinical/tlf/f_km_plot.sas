/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/f_km_plot.sas
* Purpose  : Figure 14.2.1 Distribution of time to first related TEAE
* Input    : adam.adtte
* Output   : f_14_2_1.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_util.sas";

data tte;
  set adam.adtte;
  where paramcd = "TTRAE" and saffl = "Y";
  week = aval / 7;
run;

%m_nobs(data=tte, mvar=ntte);

data _null_;
  set tte(keep=week) end=eof;
  retain maxwk 0;
  maxwk = max(maxwk, week);
  if eof then call symputx("maxweek", ceil(maxwk / 4) * 4);
run;

%put NOTE: x axis runs to week &maxweek with &ntte subjects.;

ods rtf file="&outpath/f_14_2_1.rtf" style=journal;
ods graphics on / width=9in height=5in imagefmt=png;

title1 "Study &studyid";
title2 "Figure 14.2.1 Time to First Related TEAE (N=&ntte)";

proc sgplot data=tte;
  histogram week / group=trt01an transparency=0.5;
  xaxis label="Weeks since first dose" values=(0 to &maxweek by 4);
  yaxis label="Percent of subjects";
run;

ods graphics off;
ods rtf close;
title;
