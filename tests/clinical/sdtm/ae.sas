/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/ae.sas
* Purpose  : SDTM AE
* Input    : raw.ae sdtm.dm
* Output   : sdtm.ae
*****************************************************************************/

%include "setup.sas";
%include "macros/m_dtc2dt.sas";
%include "macros/m_assert.sas";

proc sql;
  create table ae0 as
    select d.usubjid,
           d.rfstdtc,
           a.aeterm,
           a.aedecod,
           a.aebodsys,
           a.aestdtc,
           a.aeendtc,
           a.aesev,
           a.aeser,
           a.aerel,
           a.aeacn,
           a.aeout
    from raw.ae as a
         inner join sdtm.dm as d
         on a.subjid = d.subjid
    where a.aeterm ne " "
    order by d.usubjid, a.aestdtc, a.aeterm;
quit;

data ae1;
  length studyid $12 domain $2 aesev $8 aerel $20 aeser $1 aeenrf $8;
  set ae0;
  studyid = "&studyid";
  domain  = "AE";
  aeterm  = strip(upcase(aeterm));
  aesev   = upcase(aesev);
  aerel   = upcase(aerel);
  if missing(aeser) then aeser = "N";

  %m_dtc2dt(dtc=rfstdtc, dt=rfstdt);
  %m_dtc2dt(dtc=aestdtc, dt=astdt);
  %m_dtc2dt(dtc=aeendtc, dt=aendt);

  if n(astdt, rfstdt) = 2 then aestdy = astdt - rfstdt + (astdt >= rfstdt);
  if n(aendt, rfstdt) = 2 then aeendy = aendt - rfstdt + (aendt >= rfstdt);

  if missing(aeendtc) and upcase(aeout) ne "FATAL" then aeenrf = "ONGOING";
  drop rfstdt astdt aendt;
run;

proc sort data=ae1;
  by usubjid aestdtc aeterm;
run;

data sdtm.ae(label="Adverse Events");
  retain aeseq;
  set ae1;
  by usubjid;
  if first.usubjid then aeseq = 0;
  aeseq + 1;
  keep studyid domain usubjid aeseq aeterm aedecod aebodsys aesev aeser aerel aeacn
       aeout aestdtc aeendtc aestdy aeendy aeenrf;
  label aeseq   = "Sequence Number"
        aeterm  = "Reported Term for the Adverse Event"
        aedecod = "Dictionary-Derived Term"
        aebodsys = "Body System or Organ Class";
run;

%m_assert_unique(data=sdtm.ae, by=usubjid aeseq, label=SDTM.AE);

data _null_;
  set sdtm.ae end=eof;
  if aeser = "Y" then nser + 1;
  if eof then call symputx("nser", nser);
run;

%put NOTE: AE contains &nser serious events.;
