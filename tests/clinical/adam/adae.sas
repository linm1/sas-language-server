/*****************************************************************************
* Study    : XYZ-101
* Program  : adam/adae.sas
* Purpose  : ADaM ADAE with treatment emergent and occurrence flags
* Input    : adam.adsl sdtm.ae
* Output   : adam.adae
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";

%let adslvars = usubjid siteid age agegr1 sex race trt01a trt01an trtsdt trtedt saffl;

proc sort data=adam.adsl out=adsl(keep=&adslvars);
  by usubjid;
run;

proc sort data=sdtm.ae out=ae;
  by usubjid aeseq;
run;

data adae0;
  length trtemfl $1 astdtf $1 aendtf $1;
  merge ae(in=inae) adsl(in=inadsl);
  by usubjid;
  if inae and inadsl;

  %m_dtc2dt(dtc=aestdtc, dt=astdt, flg=astdtf);
  %m_dtc2dt(dtc=aeendtc, dt=aendt, flg=aendtf);

  if n(astdt, trtsdt) = 2 then astdy = astdt - trtsdt + (astdt >= trtsdt);
  if n(aendt, trtsdt) = 2 then aendy = aendt - trtsdt + (aendt >= trtsdt);
  if n(astdt, aendt) = 2 then adurn = aendt - astdt + 1;

  if not missing(trtsdt) and (astdt >= trtsdt or missing(astdt))
     and (missing(astdt) or astdt <= trtedt + 30) then trtemfl = "Y";

  select (aesev);
    when ("MILD")     aesevn = 1;
    when ("MODERATE") aesevn = 2;
    when ("SEVERE")   aesevn = 3;
    otherwise         aesevn = 3;
  end;

  relgr1 = (aerel in ("RELATED" "PROBABLE" "POSSIBLE"));
run;

/* First occurrence of any TEAE, by SOC and by preferred term */
proc sort data=adae0;
  by usubjid descending trtemfl astdt aeseq;
run;

data adae1;
  length aoccfl $1;
  set adae0;
  by usubjid;
  if first.usubjid and trtemfl = "Y" then aoccfl = "Y";
run;

proc sort data=adae1;
  by usubjid aebodsys descending trtemfl astdt aeseq;
run;

data adae2;
  length aoccsfl $1;
  set adae1;
  by usubjid aebodsys;
  if first.aebodsys and trtemfl = "Y" then aoccsfl = "Y";
run;

proc sort data=adae2;
  by usubjid aebodsys aedecod descending trtemfl astdt aeseq;
run;

data adae3;
  length aoccpfl $1;
  set adae2;
  by usubjid aebodsys aedecod;
  if first.aedecod and trtemfl = "Y" then aoccpfl = "Y";
run;

proc sort data=adae3 out=adam.adae(label="Adverse Events Analysis Dataset");
  by usubjid aeseq;
run;

data _null_;
  set adam.adae end=eof;
  if trtemfl = "Y" then nteae + 1;
  if eof then do;
    call symputx("nteae", nteae);
    call symputx("naerec", _n_);
  end;
run;

%put NOTE: &nteae of &naerec AE records are treatment emergent.;
