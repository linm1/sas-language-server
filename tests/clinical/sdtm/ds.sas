/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/ds.sas
* Purpose  : SDTM DS
* Input    : raw.disp sdtm.dm
* Output   : sdtm.ds
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";
%include "macros/m_assert.sas";

proc sort data=raw.disp out=ds0;
  by subjid dsstdtc;
run;

proc sort data=sdtm.dm out=dmkey(keep=subjid usubjid rfstdtc);
  by subjid;
run;

data ds1;
  length studyid $12 domain $2 epoch $10;
  merge ds0(in=a) dmkey(in=b);
  by subjid;
  if a and b;

  studyid = "&studyid";
  domain  = "DS";
  dsterm  = strip(dsterm);
  dsdecod = strip(upcase(dsdecod));

  if dsdecod = "INFORMED CONSENT OBTAINED" then do;
    dscat = "PROTOCOL MILESTONE";
    epoch = "SCREENING";
  end;
  else if dsdecod = "RANDOMIZED" then do;
    dscat = "PROTOCOL MILESTONE";
    epoch = "SCREENING";
  end;
  else do;
    dscat = "DISPOSITION EVENT";
    epoch = "TREATMENT";
  end;

  %m_dtc2dt(dtc=dsstdtc, dt=dsstdt);
  %m_dtc2dt(dtc=rfstdtc, dt=rfstdt);
  if n(dsstdt, rfstdt) = 2 then dsstdy = dsstdt - rfstdt + (dsstdt >= rfstdt);
  drop dsstdt rfstdt;
run;

proc sort data=ds1;
  by usubjid dsstdtc dsdecod;
run;

data sdtm.ds(label="Disposition");
  set ds1;
  by usubjid;
  retain dsseq;
  if first.usubjid then dsseq = 0;
  dsseq + 1;
  keep studyid domain usubjid dsseq dsterm dsdecod dscat epoch dsstdtc dsstdy;
run;

%m_assert_unique(data=sdtm.ds, by=usubjid dsseq, label=SDTM.DS);

proc freq data=sdtm.ds;
  where dscat = "DISPOSITION EVENT";
  tables dsdecod / nocum;
  title "Disposition events in study &studyid";
run;

title;
