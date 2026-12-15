/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/adhr.sas
* Purpose  : ADaM ADHR, pulse rate categories per visit for the safety summary
* Input    : adam.advs
* Output   : adam.adhr
*****************************************************************************/

%include "setup.sas";
%include "macros/m_assert.sas";

proc format;
  value hrcat
    low -< 60  = "Bradycardia"
    60 - 100   = "Normal"
    100 <- high = "Tachycardia";
run;

proc sort data=adam.advs out=hr;
  by usubjid avisitn adt;
  where paramcd = "PULSE" and anl01fl = "Y";
run;

data adhr0;
  length crit1 crit2 $40 crit1fl crit2fl $1 hrcatc $12;
  set hr;
  by usubjid;
  retain blcat;
  length blcat $12;
  if first.usubjid then blcat = " ";

  hrcatc = put(aval, hrcat.);
  if ablfl = "Y" then blcat = hrcatc;

  crit1 = "Pulse rate above 100 beats/min";
  crit2 = "Increase from baseline of 20 or more";
  if aval > 100 then crit1fl = "Y";
  else crit1fl = "N";
  if chg >= 20 then crit2fl = "Y";
  else crit2fl = "N";
run;

proc sql noprint;
  create table worst as
    select usubjid, max(aval) as maxhr, max(chg) as maxchg
    from adhr0
    where avisitn > 0
    group by usubjid;
quit;

proc sort data=worst;
  by usubjid;
run;

data adam.adhr(label="Heart Rate Analysis Dataset");
  merge adhr0(in=a) worst;
  by usubjid;
  if a;
run;

%m_assert_unique(data=adam.adhr, by=usubjid avisitn, label=ADHR);
