/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/l_deaths.sas
* Purpose  : Listing 16.2.8 Deaths
* Input    : adam.adsl adam.adae
* Output   : l_16_2_8.rtf
*****************************************************************************/

%include "setup.sas";

proc sql;
  create table deaths as
    select s.usubjid, s.trt01a, s.age, s.sex, s.trtsdt, s.dthdt,
           case when s.dthdt ne . and s.trtsdt ne . then s.dthdt - s.trtsdt + 1
                else . end as dthdy,
           a.aedecod
    from adam.adsl as s
         left join adam.adae(where=(aeout = "FATAL")) as a
         on s.usubjid = a.usubjid
    where s.dthfl = "Y"
    order by s.trt01a, s.usubjid, a.aedecod;

  %let ndeath = &sqlobs;
quit;

data deaths2;
  set deaths;
  by trt01a usubjid;
  length causes $500;
  retain causes;
  if first.usubjid then causes = " ";
  causes = catx("; ", causes, aedecod);
  if last.usubjid;
  drop aedecod;
run;

%macro listdeaths;
  %if &ndeath > 0 %then %do;
    proc report data=deaths2 nowd split="|";
      column trt01a usubjid age sex trtsdt dthdt dthdy causes;
      define trt01a  / order "Treatment";
      define usubjid / order "Subject";
      define age     / display "Age";
      define sex     / display "Sex" format=$sexf.;
      define trtsdt  / display "First Dose" format=date9.;
      define dthdt   / display "Date of Death" format=date9.;
      define dthdy   / display "Study|Day";
      define causes  / display "Fatal Adverse Events";
    run;
  %end;
  %else %do;
    data _null_;
      file print;
      put "No deaths were reported in this study.";
    run;
  %end;
%mend listdeaths;

ods escapechar = "^";
ods rtf file="&outpath/l_16_2_8.rtf" style=journal;

title1 j=l "Study &studyid" j=r "Page ^{thispage} of ^{lastpage}";
title2 j=c "Listing 16.2.8 Deaths";

%listdeaths;

ods rtf close;
title;
