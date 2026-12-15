/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/adex.sas
* Purpose  : ADaM ADEX: exposure duration, cumulative dose and intensity
* Input    : adam.adsl sdtm.ex
* Output   : adam.adex
*****************************************************************************/

%include "setup.sas";

proc sql;
  create table exsum as
    select usubjid,
           sum(exdose) as totdose,
           count(distinct exstdtc) as ndays,
           sum(exadj ne " ") as nadj
    from sdtm.ex
    group by usubjid
    order by usubjid;
quit;

proc sort data=adam.adsl out=adsl(keep=usubjid trt01a trt01an trtsdt trtedt trtdurd saffl);
  by usubjid;
  where saffl = "Y";
run;

data adex;
  length paramcd $8 param $60 parcat1 $20;
  merge adsl(in=a) exsum(in=b);
  by usubjid;
  if a and b;

  parcat1 = "EXPOSURE";
  select (trt01an);
    when (1) plandose = 0;
    when (2) plandose = 50;
    when (3) plandose = 100;
    otherwise plandose = .;
  end;

  paramcd = "TRTDUR";  param = "Treatment Duration (days)";      aval = trtdurd;  output;
  paramcd = "CUMDOSE"; param = "Cumulative Dose (mg)";           aval = totdose;  output;
  paramcd = "NADJ";    param = "Number of Dose Adjustments";     aval = nadj;     output;
  if plandose > 0 and trtdurd > 0 then do;
    paramcd = "DOSINT";
    param   = "Dose Intensity (%)";
    aval    = 100 * totdose / (plandose * trtdurd);
    output;
  end;
  keep usubjid trt01a trt01an saffl parcat1 paramcd param aval;
run;

proc sort data=adex out=adam.adex(label="Exposure Analysis Dataset");
  by usubjid paramcd;
run;

%if %sysfunc(exist(adam.adex)) %then %do;
  %put NOTE: ADEX created for study &studyid..;
%end;
