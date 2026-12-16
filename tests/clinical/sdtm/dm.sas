/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/dm.sas
* Purpose  : SDTM DM from demography, randomisation, exposure and disposition
* Input    : raw.demog raw.rand raw.expo raw.disp
* Output   : sdtm.dm
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";
%include "macros/m_count.sas";

proc sort data=raw.demog out=demog nodupkey;
  by subjid;
run;

proc sort data=raw.rand out=rand(keep=subjid randdtc armcd);
  by subjid;
run;

/* First and last dosing dates per subject */
proc sql;
  create table exdates as
    select subjid,
           min(exstdtc) as rfxstdtc length=10,
           max(coalescec(exendtc, exstdtc)) as rfxendtc length=10
    from raw.expo
    where exdose >= 0 and exstdtc ne " "
    group by subjid
    order by subjid;

  create table deaths as
    select subjid, min(dsstdtc) as dthdtc length=10
    from raw.disp
    where upcase(dsdecod) = "DEATH"
    group by subjid
    order by subjid;
quit;

data dm0;
  length studyid $12 domain $2 usubjid $30 rfstdtc rfendtc $10 arm actarm $20
         actarmcd $8 ageu $5 dthfl $1;
  merge demog(in=indm) rand(in=inrand) exdates(in=inex) deaths(in=indth);
  by subjid;
  if indm;

  studyid = "&studyid";
  domain  = "DM";
  usubjid = catx("-", studyid, siteid, subjid);
  rfstdtc = rfxstdtc;
  rfendtc = rfxendtc;

  %m_dtc2dt(dtc=brthdtc, dt=brthdt);
  %m_dtc2dt(dtc=rficdtc, dt=rficdt);

  if n(brthdt, rficdt) = 2 then age = floor(yrdif(brthdt, rficdt, "AGE"));
  if age ne . then ageu = "YEARS";

  select (armcd);
    when ("PBO")    arm = "&trt1";
    when ("XYZ50")  arm = "&trt2";
    when ("XYZ100") arm = "&trt3";
    otherwise do;
      armcd = "SCRNFAIL";
      arm   = "Screen Failure";
    end;
  end;

  if inex then do;
    actarmcd = armcd;
    actarm   = arm;
  end;
  else if inrand then do;
    actarmcd = "NOTTRT";
    actarm   = "Not Treated";
  end;

  if indth then dthfl = "Y";
run;

proc sort data=dm0;
  by usubjid;
run;

data sdtm.dm(label="Demographics");
  retain studyid domain usubjid subjid rfstdtc rfendtc rficdtc dthdtc dthfl siteid
         brthdtc age ageu sex race ethnic armcd arm actarmcd actarm country;
  set dm0;
  keep studyid domain usubjid subjid rfstdtc rfendtc rficdtc dthdtc dthfl siteid
       brthdtc age ageu sex race ethnic armcd arm actarmcd actarm country;
  label studyid  = "Study Identifier"
        domain   = "Domain Abbreviation"
        usubjid  = "Unique Subject Identifier"
        rfstdtc  = "Subject Reference Start Date/Time"
        rfendtc  = "Subject Reference End Date/Time"
        arm      = "Description of Planned Arm"
        actarm   = "Description of Actual Arm";
run;

%m_count(data=sdtm.dm, mvar=ndm);
%m_count(data=sdtm.dm, mvar=nrand, where=%str(armcd ne "SCRNFAIL"));

%put NOTE: DM has &ndm subjects, &nrand randomised.;

%if &ndm = 0 %then %do;
  %put NOTE: DM is empty, check the raw demography extract.;
%end;
