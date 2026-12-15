/*****************************************************************************
* Study    : XYZ-101
* Program  : sdtm/suppqual.sas
* Purpose  : Supplemental qualifiers for DM and AE
* Input    : sdtm.dm sdtm.ae raw.demog
* Output   : sdtm.suppdm sdtm.suppae
*****************************************************************************/

%include "setup.sas";

/* Build one SUPP-- data set from a wide data set holding the qualifiers */
%macro supp(data=, domain=, idvar=, qvars=, qlabels=, out=);
  %local i nvar qnam qlabel;
  %let nvar = %sysfunc(countw(&qvars, %str( )));

  data &out;
    length studyid $12 rdomain $2 usubjid $30 idvar $8 idvarval $20
           qnam $8 qlabel $40 qval $200 qorig $8;
    set &data;
    rdomain = "&domain";
    %if %length(&idvar) > 0 %then %do;
      idvar    = upcase("&idvar");
      idvarval = strip(put(&idvar, best12.));
    %end;
    %else %do;
      idvar    = " ";
      idvarval = " ";
    %end;
    %do i = 1 %to &nvar;
      %let qnam   = %scan(&qvars, &i, %str( ));
      %let qlabel = %scan(&qlabels, &i, |);
      if not missing(&qnam) then do;
        qnam   = upcase("&qnam");
        qlabel = "&qlabel";
        qval   = strip(&qnam);
        qorig  = "CRF";
        output;
      end;
    %end;
    keep studyid rdomain usubjid idvar idvarval qnam qlabel qval qorig;
  run;

  proc sort data=&out;
    by studyid rdomain usubjid idvar idvarval qnam;
  run;
%mend supp;

proc sort data=raw.demog out=demog nodupkey;
  by subjid;
run;

proc sort data=sdtm.dm out=dm;
  by subjid;
run;

data dmq;
  length raceoth $40 invname $40;
  merge dm(in=a keep=studyid usubjid subjid) demog(keep=subjid race invnam);
  by subjid;
  if a;
  if upcase(race) = "OTHER" then raceoth = "Not specified";
  invname = invnam;
run;

%supp(data=dmq, domain=DM, idvar=, qvars=raceoth invname,
      qlabels=Race Other Specify|Investigator Name, out=sdtm.suppdm);

data aeq;
  length aetrtem aesi $1;
  set sdtm.ae;
  if aestdy >= 1 then aetrtem = "Y";
  else aetrtem = "N";
  if index(upcase(aedecod), "HEPAT") > 0 then aesi = "Y";
run;

%supp(data=aeq, domain=AE, idvar=aeseq, qvars=aetrtem aesi,
      qlabels=Treatment Emergent Flag|Adverse Event of Special Interest,
      out=sdtm.suppae);

proc sql noprint;
  select count(*) into :nsuppae trimmed from sdtm.suppae;
quit;

%put NOTE: SUPPAE has &nsuppae records.;
