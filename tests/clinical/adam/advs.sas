/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/advs.sas
* Purpose  : ADaM ADVS with analysis visit windows
* Input    : adam.adsl sdtm.vs
* Output   : adam.advs
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";

proc sort data=sdtm.vs out=vs;
  by usubjid vstestcd vsdtc;
run;

proc sort data=adam.adsl out=adsl(keep=usubjid trt01a trt01an trtsdt saffl);
  by usubjid;
run;

data advs0;
  length paramcd $8 param $60 avisit $20 ablfl $1;
  merge vs(in=a) adsl(in=b);
  by usubjid;
  if a and b and saffl = "Y";

  paramcd = vstestcd;
  param   = catx(" ", vstest, cats("(", vsstresu, ")"));
  aval    = vsstresn;
  ablfl   = vsblfl;
  %m_dtc2dt(dtc=vsdtc, dt=adt);
  if n(adt, trtsdt) = 2 then ady = adt - trtsdt + (adt >= trtsdt);

  /* Visit windows around the scheduled study days */
  if ablfl = "Y" then do;
    avisit = "Baseline"; avisitn = 0; target = 1;
  end;
  else if 2 <= ady <= 21 then do;
    avisit = "Week 2"; avisitn = 2; target = 15;
  end;
  else if 22 <= ady <= 42 then do;
    avisit = "Week 4"; avisitn = 4; target = 29;
  end;
  else if 43 <= ady <= 70 then do;
    avisit = "Week 8"; avisitn = 8; target = 57;
  end;
  else if 71 <= ady <= 98 then do;
    avisit = "Week 12"; avisitn = 12; target = 85;
  end;
  else goto unmapped;
  absdiff = abs(ady - target);
  output;
  return;

unmapped:
  avisit  = "Unscheduled";
  avisitn = 99;
  absdiff = .;
  output;
run;

/* One analysis record per window: the closest to the target day */
proc sort data=advs0;
  by usubjid paramcd avisitn absdiff adt;
run;

data advs1;
  length anl01fl $1;
  set advs0;
  by usubjid paramcd avisitn;
  if first.avisitn and avisitn ne 99 then anl01fl = "Y";
run;

data base(keep=usubjid paramcd base);
  set advs1;
  where ablfl = "Y";
  base = aval;
run;

proc sort data=base nodupkey;
  by usubjid paramcd;
run;

data adam.advs(label="Vital Signs Analysis Dataset");
  merge advs1(in=a) base;
  by usubjid paramcd;
  if a;
  if avisitn > 0 and not missing(base) then do;
    chg = aval - base;
    if base ne 0 then pchg = 100 * chg / base;
  end;
  keep usubjid trt01a trt01an saffl paramcd param aval base chg pchg ablfl anl01fl
       avisit avisitn adt ady vsseq;
run;

proc means data=adam.advs n mean std min max maxdec=2;
  where anl01fl = "Y";
  class paramcd avisitn;
  var aval chg;
  title "ADVS value check";
run;

title;
