/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/admh.sas
* Purpose  : ADaM ADMH, medical history with subject level variables
* Input    : adam.adsl sdtm.mh
* Output   : adam.admh
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";
%include "macros/m_util.sas";

proc sort data=sdtm.mh out=mh;
  by usubjid mhseq;
run;

proc sort data=adam.adsl out=adsl(keep=usubjid trt01a trt01an saffl ittfl randdt);
  by usubjid;
run;

data admh0;
  length ongofl prefl $1 mhdecod1 $200;
  merge mh(in=a) adsl(in=b);
  by usubjid;
  if a and b;

  %m_dtc2dt(dtc=mhstdtc, dt=astdt, flg=astdtf);
  if not missing(astdt) and astdt <= randdt then prefl = "Y";
  mhdecod1 = coalescec(mhdecod, mhterm);
run;

proc sort data=admh0;
  by usubjid mhbodsys mhdecod1;
run;

data admh1;
  set admh0;
  by usubjid mhbodsys mhdecod1;
  length aoccfl aoccsfl aoccpfl $1;
  if first.usubjid then aoccfl = "Y";
  if first.mhbodsys then aoccsfl = "Y";
  if first.mhdecod1 then aoccpfl = "Y";
run;

proc sort data=admh1 out=adam.admh(label="Medical History Analysis Dataset");
  by usubjid mhseq;
run;

%m_nobs(data=adam.admh, mvar=nmh);
%put NOTE: ADMH has &nmh records.;
%m_dropwork(list=admh0 admh1);
