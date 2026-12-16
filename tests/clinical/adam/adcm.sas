/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/adcm.sas
* Purpose  : ADaM ADCM with prior and concomitant flags
* Input    : adam.adsl sdtm.cm
* Output   : adam.adcm
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";

proc sql;
  create table adcm0 as
    select c.*, s.trt01a, s.trt01an, s.trtsdt, s.trtedt, s.saffl
    from sdtm.cm as c
         left join adam.adsl as s
         on c.usubjid = s.usubjid
    where s.saffl = "Y"
    order by c.usubjid, c.cmseq;
quit;

data adcm1;
  length prefl confl $1 cmclass $40;
  set adcm0;
  by usubjid;

  %m_dtc2dt(dtc=cmstdtc, dt=astdt, flg=astdtf);
  %m_dtc2dt(dtc=cmendtc, dt=aendt, flg=aendtf);

  if not missing(astdt) and astdt < trtsdt then prefl = "Y";
  if (missing(aendt) or aendt >= trtsdt) and (missing(astdt) or astdt <= trtedt)
    then confl = "Y";

  if missing(cmdecod) then cmclass = "UNCODED";
  else cmclass = scan(cmdecod, 1, ",");

  retain nmed;
  if first.usubjid then nmed = 0;
  if confl = "Y" then nmed + 1;
run;

proc sort data=adcm1 out=adam.adcm(label="Concomitant Medications Analysis Dataset");
  by usubjid cmclass cmtrt;
run;

data occur;
  set adam.adcm;
  by usubjid cmclass;
  length aoccfl aocccfl $1;
  if first.usubjid then aoccfl = "Y";
  if first.cmclass then aocccfl = "Y";
run;

proc sql noprint;
  select count(distinct usubjid) into :nconsubj trimmed
    from occur
    where confl = "Y";
quit;

%put NOTE: &nconsubj subjects took a concomitant medication.;
