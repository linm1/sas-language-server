/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/adsl.sas
* Purpose  : ADaM ADSL, one record per randomised subject
* Input    : sdtm.dm sdtm.ex sdtm.ds sdtm.vs
* Output   : adam.adsl
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";
%include "macros/m_count.sas";
%include "macros/m_assert.sas";

proc sort data=sdtm.dm out=dm;
  by usubjid;
  where armcd ne "SCRNFAIL";
run;

/* Exposure summary */
proc sql;
  create table ex as
    select usubjid,
           min(exstdtc) as exfirst length=10,
           max(coalescec(exendtc, exstdtc)) as exlast length=10,
           sum(exdose) as cumdose
    from sdtm.ex
    group by usubjid
    order by usubjid;
quit;

/* End of study status */
data eos(keep=usubjid eosstt dcsreas eosdtc);
  length eosstt $12 dcsreas $100 eosdtc $10;
  set sdtm.ds;
  by usubjid;
  where dscat = "DISPOSITION EVENT";
  if last.usubjid;
  eosdtc = dsstdtc;
  if dsdecod = "COMPLETED" then eosstt = "COMPLETED";
  else do;
    eosstt  = "DISCONTINUED";
    dcsreas = dsdecod;
  end;
run;

/* Baseline height and weight */
proc sort data=sdtm.vs out=vsbl(keep=usubjid vstestcd vsstresn);
  by usubjid vstestcd;
  where vsblfl = "Y" and vstestcd in ("HEIGHT" "WEIGHT");
run;

proc transpose data=vsbl out=bl(drop=_name_);
  by usubjid;
  id vstestcd;
  var vsstresn;
run;

data adsl0;
  length agegr1 $6 trt01p trt01a $20 saffl ittfl complfl $1;
  merge dm(in=indm) ex(in=inex) eos(in=ineos) bl(rename=(height=heightbl weight=weightbl));
  by usubjid;
  if indm;

  agegr1  = strip(put(age, agegrpf.));
  agegr1n = input(put(age, agegrpn.), 8.);
  racen   = input(put(race, $racen.), 8.);

  trt01p  = arm;
  trt01pn = input(put(armcd, $armcdn.), ?? 8.);
  if inex then do;
    trt01a  = actarm;
    trt01an = trt01pn;
    saffl   = "Y";
  end;
  else saffl = "N";
  ittfl = "Y";

  %m_dtc2dt(dtc=exfirst, dt=trtsdt);
  %m_dtc2dt(dtc=exlast, dt=trtedt);
  %m_dtc2dt(dtc=rficdtc, dt=randdt);
  %m_dtc2dt(dtc=dthdtc, dt=dthdt);
  %m_dtc2dt(dtc=eosdtc, dt=eosdt);

  if n(trtsdt, trtedt) = 2 then trtdurd = trtedt - trtsdt + 1;
  if n(weightbl, heightbl) = 2 and heightbl > 0 then
    bmibl = round(weightbl / (heightbl / 100) ** 2, 0.1);

  if ineos and eosstt = "COMPLETED" then complfl = "Y";
  else complfl = "N";
  if not ineos then eosstt = "ONGOING";
  drop exfirst exlast;
run;

data adam.adsl(label="Subject-Level Analysis Dataset");
  retain studyid usubjid subjid siteid age ageu agegr1 agegr1n sex race racen ethnic
         country armcd arm trt01p trt01pn trt01a trt01an;
  set adsl0;
  keep studyid usubjid subjid siteid age ageu agegr1 agegr1n sex race racen ethnic
       country armcd arm trt01p trt01pn trt01a trt01an trtsdt trtedt trtdurd cumdose
       randdt dthdt dthfl eosdt eosstt dcsreas saffl ittfl complfl heightbl weightbl bmibl;
  label trt01p   = "Planned Treatment for Period 01"
        trt01a   = "Actual Treatment for Period 01"
        trtsdt   = "Date of First Exposure to Treatment"
        trtedt   = "Date of Last Exposure to Treatment"
        saffl    = "Safety Population Flag"
        ittfl    = "Intent-To-Treat Population Flag"
        bmibl    = "Baseline BMI (kg/m2)";
run;

%m_assert_unique(data=adam.adsl, by=usubjid, label=ADSL);
%m_count(data=adam.adsl, mvar=nitt, where=%str(ittfl = "Y"));
%m_count(data=adam.adsl, mvar=nsaf, where=%str(saffl = "Y"));

%put NOTE: ADSL ITT=&nitt safety=&nsaf;

%if &nsaf > &nitt %then %do;
  %put NOTE: Safety population is larger than ITT, review the flags.;
%end;
%else %do;
  %put NOTE: Population flags are consistent.;
%end;
