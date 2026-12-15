/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/lb.sas
* Purpose  : SDTM LB with standard units, reference range indicator and baseline
* Input    : raw.lab sdtm.dm
* Output   : sdtm.lb
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";

proc sort data=raw.lab out=lab0;
  by subjid lbtestcd visitnum lbdtc;
run;

proc sort data=sdtm.dm out=dmkey(keep=subjid usubjid rfstdtc);
  by subjid;
run;

data lb1;
  length studyid $12 domain $2 lborres lbstresc $20 lborresu lbstresu $12 lbnrind $8;
  merge lab0(in=inlab) dmkey(in=indm);
  by subjid;
  if inlab and indm;

  studyid  = "&studyid";
  domain   = "LB";
  lborres  = strip(lbres);
  lborresu = lbunit;
  lbstresn = input(compress(lbres, "<>"), ?? best32.);
  lbstresu = lbunit;
  factor   = 1;

  /* Convert conventional units to SI units */
  if lbtestcd = "GLUC" and lbunit = "mg/dL" then link to_mmol;
  else if lbtestcd = "CREAT" and lbunit = "mg/dL" then link to_umol;
  else if lbtestcd = "BILI" and lbunit = "mg/dL" then link to_bili;

  if lbstresn ne . then do;
    lbstresn = lbstresn * factor;
    lbstnrlo = lbnrlo * factor;
    lbstnrhi = lbnrhi * factor;
    lbstresc = strip(put(lbstresn, best12.));
  end;
  else lbstresc = strip(lbres);

  if n(lbstresn, lbstnrlo) = 2 and lbstresn < lbstnrlo then lbnrind = "LOW";
  else if n(lbstresn, lbstnrhi) = 2 and lbstresn > lbstnrhi then lbnrind = "HIGH";
  else if lbstresn ne . then lbnrind = "NORMAL";
  return;

  to_mmol:
    factor = 0.0555;
    lbstresu = "mmol/L";
  return;

  to_umol:
    factor = 88.4;
    lbstresu = "umol/L";
  return;

  to_bili:
    factor = 17.1;
    lbstresu = "umol/L";
  return;
run;

/* Baseline: last non-missing result on or before first dose */
proc sort data=lb1;
  by usubjid lbtestcd lbdtc;
run;

data base(keep=usubjid lbtestcd basedtc);
  set lb1;
  by usubjid lbtestcd;
  retain basedtc;
  length basedtc $16;
  if first.lbtestcd then basedtc = " ";
  if lbstresn ne . and substr(lbdtc, 1, 10) <= rfstdtc then basedtc = lbdtc;
  if last.lbtestcd and basedtc ne " " then output;
run;

data lb2;
  length lbblfl $1;
  merge lb1(in=a) base(in=b);
  by usubjid lbtestcd;
  if a;
  if b and lbdtc = basedtc then lbblfl = "Y";
  %m_dtc2dt(dtc=lbdtc, dt=lbdt);
  %m_dtc2dt(dtc=rfstdtc, dt=rfstdt);
  if n(lbdt, rfstdt) = 2 then lbdy = lbdt - rfstdt + (lbdt >= rfstdt);
  drop lbdt rfstdt basedtc factor;
run;

proc sort data=lb2;
  by usubjid lbtestcd visitnum lbdtc;
run;

data sdtm.lb(label="Laboratory Test Results");
  set lb2;
  by usubjid;
  retain lbseq;
  if first.usubjid then lbseq = 0;
  lbseq + 1;
  keep studyid domain usubjid lbseq lbtestcd lbtest lbcat lborres lborresu lbstresc
       lbstresn lbstresu lbstnrlo lbstnrhi lbnrind lbblfl visitnum visit lbdtc lbdy;
run;

proc freq data=sdtm.lb noprint;
  tables lbtestcd * lbstresu / out=unitchk(drop=percent);
run;

data _null_;
  set unitchk end=eof;
  by lbtestcd;
  if not (first.lbtestcd and last.lbtestcd) then nmixed + 1;
  if eof then call symputx("nmixed", nmixed);
run;

%put NOTE: LB rows with mixed standard units: &nmixed;
